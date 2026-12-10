//! What each action does to its element, once the element is ready for it, and what the mouse
//! does on its own: dragging, and moving, pressing and turning the wheel by hand.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::MouseAction;
use super::fields::{select, upload};
use super::ready::{Aim, Use, attempt, confirm, ready};
use super::scroll::into_view;
use crate::cdp::{Event, unknown};
use crate::commands::Output;
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::{Button, Hand, Point};
use crate::target::{self, Element, Target, lost};

/// What a click that asked for a file picker prints.
pub(super) const CHOOSER_KEPT_CLOSED: &str =
    "the page asked for a file picker, which stays closed: use `stophium upload <ref> <paths>`";

/// What [`settled`] calls in an isolated world in a browser without stophium's patches.
const SETTLED: &str = "function () {}";

/// Whether the element has the focus, looking through shadow roots, or for an editable region
/// whether the focus is inside it; and whether the browser presents itself as a Mac's, where
/// shortcuts take Meta for Control.
const FOCUSED: &str = "function () {
  let active = document.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  const focused = active === this || (this.isContentEditable && this.contains(active));
  return [focused, navigator.platform.startsWith('Mac')];
}";

/// Something to do to one element.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Action {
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
    /// Whether it reads the element's state and box first, as every action with the pointer
    /// or the keyboard does.
    pub(super) fn places(&self) -> bool {
        !matches!(self, Self::Focus | Self::Upload(_) | Self::ScrollIntoView)
    }

    /// What the command prints it did, such as `clicked`.
    pub(super) fn done(&self) -> &'static str {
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

/// A fact worth printing about what an action did, such as `changed`, as its JSON field.
pub(super) type Detail = (&'static str, Value);

/// Does `action` to `element` with real input where a person would use the mouse or
/// keyboard.
pub(super) fn perform(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    action: &Action,
) -> Result<Option<Detail>> {
    match action {
        Action::Click | Action::Dblclick => {
            press(
                frame,
                hand,
                element,
                if *action == Action::Click { 1 } else { 2 },
            )?;
            settled(frame, element);
            let chooser = |event: &Event| event.method == "Page.fileChooserOpened";
            let opened = frame.connection.wait_for(chooser, Duration::ZERO, "");
            return Ok(opened
                .is_ok()
                .then(|| ("file_chooser", CHOOSER_KEPT_CLOSED.into())));
        }
        Action::Hover => {
            let at = point(frame, hand, element, Use::Hover)?.at;
            let to = frame.in_tab(at)?;
            hand.move_to(frame, to)?;
        }
        Action::Focus => focus(frame, element)?,
        Action::Check | Action::Uncheck => {
            return check(frame, hand, element, *action == Action::Check);
        }
        Action::Fill(text) | Action::Type(text) => {
            ready(frame, hand, element, Use::Type)?;
            let mac = click_into(frame, hand, element)?;
            if matches!(action, Action::Fill(_)) {
                hand.replace(frame, mac, text)?;
            } else {
                hand.type_text(frame, text)?;
            }
        }
        Action::Select(values) => return select(frame, hand, element, values),
        Action::Upload(paths) => return upload(frame, element, paths),
        Action::ScrollIntoView => into_view(frame, hand, element, None).map(drop)?,
    }
    Ok(None)
}

/// Waits for the element's frame to run what a click started at once, such as an
/// `input.click()` in its handler: Chromium reports a file picker such a handler asked for
/// before it answers a call to the frame. The call reads the element without a script where
/// the browser can.
fn settled(frame: &mut Frame, element: &Element) {
    let node = json!({"backendNodeId": element.node});
    if frame
        .read_node(node, "")
        .is_err_and(|failure| unknown(&failure))
    {
        frame.call_on(element.node, SETTLED, &[]).ok();
    }
}

/// Where the pointer goes to use the element, once it is ready.
pub(super) fn point(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    purpose: Use,
) -> Result<Aim> {
    ready(frame, hand, element, purpose)?
        .ok_or_else(|| Failure::new(Code::Protocol, "no point to act at"))
}

/// Moves the mouse onto the element, checks nothing came over it on the way, and clicks
/// `count` times. The check needs the page to have had the move, which Chromium gives it only
/// at the next frame, so the move is waited for here.
fn press(frame: &mut Frame, hand: &mut Hand, element: &Element, count: u8) -> Result<()> {
    let aim = point(frame, hand, element, Use::Press)?;
    let to = frame.in_tab(aim.at)?;
    hand.move_to(frame, to)?;
    confirm(frame, element, aim)?;
    hand.clicks(frame, count)
}

/// Puts the text cursor in the element as a person does, with a click, unless it has the
/// focus already. Nothing is checked between the move and the click, so the move is not waited
/// for: Chromium answers a move only at the next frame, and dispatches a queued move as soon as
/// a press follows it, so the page still sees the move first. An element no pointer reaches right now, such as a field drawn off screen
/// under a custom control, is focused directly instead. Fails when the page moves the focus
/// elsewhere as the element takes it, so text never goes into another field. Says whether the
/// browser presents itself as a Mac's.
fn click_into(frame: &mut Frame, hand: &mut Hand, element: &Element) -> Result<bool> {
    let (focused, mac) = focused(frame, element)?;
    if focused {
        return Ok(mac);
    }
    if let Some(aim) = attempt(frame, hand, element, Use::Press)?.ok().flatten() {
        let to = frame.in_tab(aim.at)?;
        hand.move_sending(frame, to)?;
        hand.clicks(frame, 1)?;
    } else {
        focus(frame, element)?;
    }
    keeps_focus(frame, element)
}

/// Fails unless the element has the focus; says whether the browser presents itself as a
/// Mac's.
pub(super) fn keeps_focus(frame: &mut Frame, element: &Element) -> Result<bool> {
    let (focused, mac) = focused(frame, element)?;
    if focused {
        return Ok(mac);
    }
    let message = format!(
        "{} lost the focus to another element as it took it",
        element.name
    );
    Err(Failure::new(Code::Covered, message))
}

/// Whether the element has the focus, and whether the browser presents itself as a Mac's.
fn focused(frame: &mut Frame, element: &Element) -> Result<(bool, bool)> {
    let node = json!({"backendNodeId": element.node});
    let focused = match frame.read_node(node, "focused") {
        Err(failure) if unknown(&failure) => frame.call_on(element.node, FOCUSED, &[]),
        read => read.map(|read| read.and_then(|(_, value)| value).unwrap_or_default()),
    };
    let focused = focused.map_err(|failure| lost(element, failure))?;
    let yes = |index: usize| focused.get(index) == Some(&Value::Bool(true));
    Ok((yes(0), yes(1)))
}

pub(super) fn focus(frame: &mut Frame, element: &Element) -> Result<()> {
    frame
        .call("DOM.focus", json!({"backendNodeId": element.node}))
        .map_err(|failure| lost(element, failure))?;
    Ok(())
}

/// Clicks a checkbox, radio or switch when it is not already as wanted, then checks it took.
fn check(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    wanted: bool,
) -> Result<Option<Detail>> {
    let wanted = if wanted { "true" } else { "false" };
    let Some(before) = ticked(frame, element)? else {
        let message = format!("{} is not a checkbox, radio or switch", element.name);
        return Err(Failure::new(Code::NotEditable, message));
    };
    if before != wanted {
        press(frame, hand, element, 1)?;
        let after = ticked(frame, element)?;
        if after.as_deref() != Some(wanted) {
            let now = after.as_deref().unwrap_or("not checkable");
            let message = format!("{} is {now} after the click", element.name);
            return Err(Failure::maybe_ran(Code::NotEditable, message));
        }
    }
    Ok(Some(("changed", (before != wanted).into())))
}

/// `true`, `false` or `mixed` for a checkbox, radio or switch; `None` for other elements.
fn ticked(frame: &mut Frame, element: &Element) -> Result<Option<String>> {
    let state = element::state(frame, element)?;
    Ok(state.checkable().map(str::to_owned))
}

/// Presses the mouse on `source`, carries it to `target` and lets go there. Both have to be
/// in view, and may be in different frames; the button is released even when the move fails.
pub(super) fn drag(
    frame: &mut Frame,
    hand: &mut Hand,
    source: &Target,
    target: &Target,
) -> Result<Output> {
    let from = target::find(frame, source)?;
    let start = point(frame, hand, &from, Use::Press)?.at;
    let start = frame.in_tab(start)?;
    let onto = target::find(frame, target)?;
    let viewport = frame.viewport()?;
    let middle = element::border(frame, &onto)?
        .filter(|rect| !rect.is_empty())
        .map(element::Rect::center)
        .filter(|(x, y)| (0.0..viewport.width).contains(x) && (0.0..viewport.height).contains(y));
    let Some((x, y)) = middle else {
        let message = format!("{} is not in view: scroll so both ends show", onto.name);
        return Err(Failure::new(Code::Hidden, message));
    };
    let end = frame.in_tab(Point { x, y })?;
    hand.move_to(frame, start)?;
    hand.down(frame, Button::Left, 1)?;
    let nudge = Point {
        x: start.x + 8.0,
        y: start.y + 6.0,
    };
    let carried = hand
        .move_to(frame, nudge)
        .and_then(|()| hand.move_to(frame, end));
    hand.up(frame, Button::Left, 1)?;
    carried?;
    let json = json!({"action": "dragged", "source": from.name, "target": onto.name});
    Ok(Output::new("ok", json))
}

/// Moves, presses, releases or turns the mouse with no element involved. A button pressed
/// here stays held for the next command until `mouse up`.
pub(super) fn mouse(frame: &mut Frame, hand: &mut Hand, action: MouseAction) -> Result<String> {
    Ok(match action {
        MouseAction::Move { x, y } => {
            hand.move_to(frame, Point { x, y })?;
            format!("moved the mouse to {x},{y}")
        }
        MouseAction::Down { button } => {
            hand.down(frame, button, 1)?;
            format!("pressed the {button:?} button").to_lowercase()
        }
        MouseAction::Up { button } => {
            hand.up(frame, button, 1)?;
            format!("released the {button:?} button").to_lowercase()
        }
        MouseAction::Wheel { dy, dx } => {
            hand.wheel(frame, dx, dy)?;
            format!("turned the wheel {dx},{dy}")
        }
    })
}
