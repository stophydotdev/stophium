//! What each action does to its element, once the element is ready for it.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::fields::{select, upload};
use super::focus::{click_into, focus};
use super::ready::{Aim, Use, confirm, ready};
use super::scroll::into_view;
use crate::cdp::{Event, unknown};
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::Hand;
use crate::target::Element;

/// What a click that asked for a file picker prints.
pub(super) const CHOOSER_KEPT_CLOSED: &str =
    "the page asked for a file picker, which stays closed: use `stophium upload <ref> <paths>`";

/// What to do when the page moved another element under the pointer on its way to the target.
const MOVED: &str = "The page moved while the mouse travelled, as a late banner or image pushes \
    it: snapshot, then retry.";
/// What to do when the page moved the focus away from a field as it took it.
const FOCUS: &str = "The page moved the focus as the field took it: snapshot, then retry; a \
    field that keeps losing it may need another one done first.";

/// What [`settled`] calls in an isolated world in a browser without stophium's patches.
const SETTLED: &str = "function () {}";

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
            let mac = click_into(frame, hand, element).map_err(refocus)?;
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
    confirm(frame, element, aim).map_err(|failure| moved(frame, element, aim, failure))?;
    hand.clicks(frame, count)
}

/// A press refused as the mouse got there: when the element itself moved off the point, as a
/// late banner pushes it, says so and advises another try; when something came over it, as a
/// tooltip, keeps the advice to close it.
fn moved(frame: &mut Frame, element: &Element, aim: Aim, failure: Failure) -> Failure {
    let rect = element::border(frame, element).ok().flatten();
    let (x, y) = (aim.at.x, aim.at.y);
    let there = rect.is_some_and(|rect| {
        (rect.x..=rect.x + rect.width).contains(&x) && (rect.y..=rect.y + rect.height).contains(&y)
    });
    if there {
        return failure;
    }
    let message = format!("{}: it moved as the mouse got there", failure.message);
    Failure {
        message,
        ..failure.advising(MOVED)
    }
}

/// A field that lost the focus as it took it fails as covered, though nothing covers it: the
/// advice is to look again, not to close something.
pub(super) fn refocus(failure: Failure) -> Failure {
    if failure.code == Code::Covered {
        failure.advising(FOCUS)
    } else {
        failure
    }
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
