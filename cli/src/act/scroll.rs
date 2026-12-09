//! Bringing an element into view with the mouse wheel, as a person scrolls to it.

use std::time::{Duration, Instant};

use crate::element::{self, Rect};
use crate::failure::Result;
use crate::frame::{Frame, Viewport};
use crate::input::Hand;
use crate::poll;
use crate::target::Element;

/// The most turns of the wheel spent reaching one element.
const TURNS: usize = 4;
const POLL: Duration = Duration::from_millis(50);
/// A turn that has not moved the element by then did nothing.
const NOTICE: Duration = Duration::from_millis(300);
/// The longest a turn's scrolling may take to come to rest.
const SETTLE: Duration = Duration::from_millis(1_500);

/// Turns the wheel until the element's box is in view from top to bottom, so the page sees a
/// person's scrolling instead of a jump with no input before it. What the wheel cannot do,
/// such as scrolling sideways, or reaching a box in another process's frame or in a
/// scrolling element the mouse is not over, is left to `DOM.scrollIntoViewIfNeeded` after it.
pub(super) fn into_view(frame: &mut Frame, hand: &mut Hand, element: &Element) -> Result<()> {
    if !frame.place.hops.is_empty() {
        return Ok(());
    }
    for _ in 0..TURNS {
        let Some(rect) = element::border(frame, element)? else {
            return Ok(());
        };
        let Some(distance) = distance(frame.viewport()?, rect, hand.aim().y) else {
            return Ok(());
        };
        hand.wheel(frame, 0.0, distance)?;
        if !moved(frame, element, rect)? {
            return Ok(());
        }
    }
    Ok(())
}

/// How far to scroll down, or up when negative, so the box's middle lands near the middle of
/// the viewport; `aim`, from -1 to 1, moves the landing up to 15% of the viewport either way.
/// `None` when the box is in view from top to bottom or fills the viewport.
fn distance(viewport: Viewport, rect: Rect, aim: f64) -> Option<f64> {
    let (top, bottom) = (rect.y, rect.y + rect.height);
    let in_view = top >= 0.0 && bottom <= viewport.height;
    let fills = top <= 0.0 && bottom >= viewport.height;
    if in_view || fills || rect.is_empty() {
        return None;
    }
    Some(f64::midpoint(top, bottom) - viewport.height * 0.15f64.mul_add(aim, 0.5))
}

/// Waits for the element to come to rest after a turn of the wheel, and says whether it moved.
fn moved(frame: &mut Frame, element: &Element, before: Rect) -> Result<bool> {
    let started = Instant::now();
    let mut last = Ok(Some(before));
    poll::until(SETTLE, POLL, || {
        let now = element::border(frame, element);
        let resting = now.as_ref().map_or(true, |now| {
            let moved = *now != Some(before);
            last.as_ref().is_ok_and(|last| last == now) && (moved || started.elapsed() > NOTICE)
        });
        last = now;
        resting.then_some(())
    });
    Ok(last? != Some(before))
}

#[cfg(test)]
mod tests {
    use super::distance;
    use crate::element::Rect;
    use crate::frame::Viewport;

    #[test]
    fn the_wheel_brings_a_box_to_the_middle_only_when_it_is_out_of_view() {
        let viewport = Viewport {
            left: 0.0,
            top: 0.0,
            width: 1_000.0,
            height: 800.0,
        };
        let rect = |y: f64, height: f64| Rect {
            x: 10.0,
            y,
            width: 100.0,
            height,
        };
        let scroll = |y: f64, height: f64, aim: f64| {
            distance(viewport, rect(y, height), aim).map(f64::round)
        };
        assert_eq!(scroll(100.0, 40.0, 0.0), None);
        assert_eq!(scroll(-50.0, 2_000.0, 0.0), None);
        assert_eq!(scroll(1_780.0, 40.0, 0.0), Some(1_400.0));
        assert_eq!(scroll(-620.0, 40.0, 1.0), Some(-1_120.0));
        assert_eq!(scroll(780.0, 40.0, -1.0), Some(520.0));
    }
}
