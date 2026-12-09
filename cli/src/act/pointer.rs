//! The mouse on its own: dragging, and moving, pressing and turning the wheel by hand.

use serde_json::json;

use super::MouseAction;
use super::perform::point;
use super::ready::Use;
use crate::commands::Output;
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::{Button, Hand, Point};
use crate::target::{self, Element, Target};

/// Presses the mouse on `source`, carries it to `target` and lets go there. Both have to be
/// in view, and may be in different frames; the button is released even when the move fails.
pub(super) fn drag(
    frame: &mut Frame,
    hand: &mut Hand,
    source: &Target,
    target: &Target,
) -> Result<Output> {
    let from = target::find(frame, source)?;
    let start = point(frame, hand, &from, Use::Press)?;
    let start = frame.in_tab(start)?;
    let onto = target::find(frame, target)?;
    let end = in_view(frame, &onto)?;
    let end = frame.in_tab(end)?;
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
    Ok(Output {
        text: format!("dragged {} onto {}", from.name, onto.name),
        json: json!({"action": "dragged", "source": from.name, "target": onto.name}),
    })
}

/// The middle of the element's box, which has to be inside the viewport.
fn in_view(frame: &mut Frame, element: &Element) -> Result<Point> {
    let viewport = frame.viewport()?;
    let middle = element::border(frame, element)?
        .filter(|rect| !rect.is_empty())
        .map(element::Rect::center)
        .filter(|(x, y)| (0.0..viewport.width).contains(x) && (0.0..viewport.height).contains(y));
    let (x, y) = middle.ok_or_else(|| {
        Failure::new(
            Code::Hidden,
            format!("{} is not in view: scroll so both ends show", element.name),
        )
    })?;
    Ok(Point { x, y })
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
