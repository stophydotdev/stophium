//! What the mouse does on its own: dragging one element onto another, and moving, pressing and
//! turning the wheel by hand.

use serde_json::json;

use super::MouseAction;
use super::perform::point;
use super::ready::Use;
use crate::commands::Output;
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::{Button, Hand, Point};
use crate::target::{self, Target};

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
pub(super) fn by_hand(frame: &mut Frame, hand: &mut Hand, action: MouseAction) -> Result<String> {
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
