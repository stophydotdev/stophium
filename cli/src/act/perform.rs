//! What each action does to its element, once the element is ready for it.

use std::path::PathBuf;

use serde_json::{Value, json};

use std::time::Duration;

use super::ready::{Use, confirm, reachable, ready};
use super::{fields, scroll};
use crate::cdp::Event;
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::Hand;
use crate::target::{Element, lost};

/// What a click that asked for a file picker prints.
pub(crate) const CHOOSER_KEPT_CLOSED: &str =
    "the page asked for a file picker, which stays closed: use `stophium upload <ref> <paths>`";

/// Whether the element has the focus, looking through shadow roots; for an editable region,
/// whether the focus is inside it.
const FOCUSED: &str = "function () {
  let active = document.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  return active === this || (this.isContentEditable && this.contains(active));
}";

/// Whether the browser presents itself as a Mac's, where shortcuts take Meta for Control.
const ON_MAC: &str = "function () { return navigator.platform.startsWith('Mac'); }";

/// Something to do to one element.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Action {
    Click,
    Dblclick,
    Hover,
    Focus,
    Check,
    Uncheck,
    Fill(String),
    Type(String),
    Select(Vec<String>),
    Upload(Vec<PathBuf>),
    ScrollIntoView,
}

impl Action {
    /// What the command prints it did, such as `clicked`.
    pub(crate) fn done(&self) -> &'static str {
        match self {
            Self::Click => "clicked",
            Self::Dblclick => "double-clicked",
            Self::Hover => "hovered",
            Self::Focus => "focused",
            Self::Check => "checked",
            Self::Uncheck => "unchecked",
            Self::Fill(_) => "filled",
            Self::Type(_) => "typed into",
            Self::Select(_) => "selected in",
            Self::Upload(_) => "uploaded to",
            Self::ScrollIntoView => "scrolled to",
        }
    }
}

/// Does `action` to `element` with real input where a person would use the mouse or
/// keyboard. Returns details worth printing, or null.
pub(crate) fn perform(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    action: &Action,
) -> Result<Value> {
    match action {
        Action::Click | Action::Dblclick => {
            press(
                frame,
                hand,
                element,
                if *action == Action::Click { 1 } else { 2 },
            )?;
            if chooser_opened(frame) {
                return Ok(json!({"file_chooser": CHOOSER_KEPT_CLOSED}));
            }
        }
        Action::Hover => {
            let at = point(frame, hand, element, Use::Hover)?;
            let to = frame.in_tab(at)?;
            hand.move_to(frame, to)?;
        }
        Action::Focus => focus(frame, element)?,
        Action::Check | Action::Uncheck => {
            return check(frame, hand, element, *action == Action::Check);
        }
        Action::Fill(text) => {
            ready(frame, hand, element, Use::Type)?;
            click_into(frame, hand, element)?;
            let mac = frame.call_on(element.node, ON_MAC, &[])? == Value::Bool(true);
            hand.select_all(frame, mac)?;
            if text.is_empty() {
                hand.press(frame, "Delete")?;
            } else {
                hand.type_text(frame, text)?;
            }
        }
        Action::Type(text) => {
            ready(frame, hand, element, Use::Type)?;
            click_into(frame, hand, element)?;
            hand.type_text(frame, text)?;
        }
        Action::Select(values) => return fields::select(frame, hand, element, values),
        Action::Upload(paths) => return fields::upload(frame, element, paths),
        Action::ScrollIntoView => {
            scroll::into_view(frame, hand, element)?;
            frame
                .call(
                    "DOM.scrollIntoViewIfNeeded",
                    json!({"backendNodeId": element.node}),
                )
                .map_err(|failure| lost(element, failure))?;
        }
    }
    Ok(Value::Null)
}

/// Where the pointer goes to use the element, once it is ready.
pub(crate) fn point(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    purpose: Use,
) -> Result<crate::input::Point> {
    ready(frame, hand, element, purpose)?
        .ok_or_else(|| Failure::new(Code::Protocol, "no point to act at"))
}

/// Puts the text cursor in the element as a person does, with a click, unless it has the
/// focus already. An element no pointer reaches right now, such as a field drawn off screen
/// under a custom control, is focused directly instead. Fails when the page moves the focus
/// elsewhere as the element takes it.
fn click_into(frame: &mut Frame, hand: &mut Hand, element: &Element) -> Result<()> {
    if !focused(frame, element)? {
        if let Some(at) = reachable(frame, hand, element)? {
            let to = frame.in_tab(at)?;
            hand.move_to(frame, to)?;
            hand.clicks(frame, 1)?;
            hand.reach_for_keyboard();
        } else {
            focus(frame, element)?;
        }
    }
    keeps_focus(frame, element)
}

/// Moves the mouse onto the element, checks nothing came over it on the way, and clicks
/// `count` times.
fn press(frame: &mut Frame, hand: &mut Hand, element: &Element, count: u8) -> Result<()> {
    let at = point(frame, hand, element, Use::Press)?;
    let to = frame.in_tab(at)?;
    hand.move_to(frame, to)?;
    confirm(frame, element, at)?;
    hand.clicks(frame, count)
}

/// How long after a click a file picker request can still arrive.
const CHOOSER_WAIT: Duration = Duration::from_millis(50);

/// Whether the click asked for a file picker, which the session keeps closed.
fn chooser_opened(frame: &mut Frame) -> bool {
    let opened = |event: &Event| event.method == "Page.fileChooserOpened";
    frame.connection.wait_for(opened, CHOOSER_WAIT, "").is_ok()
}

/// Fails when the page moved the focus elsewhere as the element took it, so text never goes
/// into another field.
pub(super) fn keeps_focus(frame: &mut Frame, element: &Element) -> Result<()> {
    if focused(frame, element)? {
        return Ok(());
    }
    Err(Failure::new(
        Code::Covered,
        format!(
            "{} lost the focus to another element as it took it",
            element.name
        ),
    ))
}

fn focused(frame: &mut Frame, element: &Element) -> Result<bool> {
    let focused = frame
        .call_on(element.node, FOCUSED, &[])
        .map_err(|failure| lost(element, failure))?;
    Ok(focused == Value::Bool(true))
}

pub(super) fn focus(frame: &mut Frame, element: &Element) -> Result<()> {
    frame
        .call("DOM.focus", json!({"backendNodeId": element.node}))
        .map_err(|failure| lost(element, failure))?;
    Ok(())
}

/// Clicks a checkbox, radio or switch when it is not already as wanted, then checks it took.
fn check(frame: &mut Frame, hand: &mut Hand, element: &Element, wanted: bool) -> Result<Value> {
    let wanted = if wanted { "true" } else { "false" };
    let Some(before) = ticked(frame, element)? else {
        return Err(Failure::new(
            Code::NotEditable,
            format!("{} is not a checkbox, radio or switch", element.name),
        ));
    };
    if before == wanted {
        return Ok(json!({"changed": false}));
    }
    press(frame, hand, element, 1)?;
    let after = ticked(frame, element)?;
    if after.as_deref() == Some(wanted) {
        return Ok(json!({"changed": true}));
    }
    Err(Failure::maybe_ran(
        Code::NotEditable,
        format!(
            "{} is {} after the click",
            element.name,
            after.as_deref().unwrap_or("not checkable")
        ),
    ))
}

/// `true`, `false` or `mixed` for a checkbox, radio or switch; `None` for other elements.
fn ticked(frame: &mut Frame, element: &Element) -> Result<Option<String>> {
    Ok(element::state(frame, element)?
        .checkable()
        .map(str::to_owned))
}
