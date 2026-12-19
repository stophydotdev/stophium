use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::MouseAction;
use super::fields::{select, upload};
use super::focus::{click_into, focus};
use super::ready::{Aim, Use, confirm, ready};
use super::scroll::into_view;
use crate::cdp::element;
use crate::cdp::frame::Frame;
use crate::cdp::input::{Button, Hand, Point};
use crate::cdp::target::{self, Element, Target};
use crate::cdp::{Event, unknown};
use crate::cli::commands::Output;
use crate::failure::{Code, Failure, Result};

pub(super) const CHOOSER_KEPT_CLOSED: &str =
    "the page asked for a file picker, which stays closed: use `stophium upload <ref> <paths>`";

const SETTLED: &str = "function () {}";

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
    pub(super) fn places(&self) -> bool {
        !matches!(self, Self::Focus | Self::Upload(_) | Self::ScrollIntoView)
    }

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

pub(super) type Detail = (&'static str, Value);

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

/// Chromium reports a file picker a click handler asked for before it answers a call to the
/// frame.
fn settled(frame: &mut Frame, element: &Element) {
    let node = json!({"backendNodeId": element.node});
    if frame
        .read_node(node, "")
        .is_err_and(|failure| unknown(&failure))
    {
        frame.call_on(element.node, SETTLED, &[]).ok();
    }
}

pub(super) fn point(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    purpose: Use,
) -> Result<Aim> {
    ready(frame, hand, element, purpose)?
        .ok_or_else(|| Failure::new(Code::Protocol, "no point to act at"))
}

/// Chromium gives the page a mouse move only at the next frame, so the move is waited for.
fn press(frame: &mut Frame, hand: &mut Hand, element: &Element, count: u8) -> Result<()> {
    let aim = point(frame, hand, element, Use::Press)?;
    let to = frame.in_tab(aim.at)?;
    hand.move_to(frame, to)?;
    confirm(frame, element, aim)?;
    hand.clicks(frame, count)
}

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

fn ticked(frame: &mut Frame, element: &Element) -> Result<Option<String>> {
    let state = element::state(frame, element)?;
    Ok(state.checkable().map(str::to_owned))
}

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
