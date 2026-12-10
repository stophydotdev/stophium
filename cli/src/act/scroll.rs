//! Turning the wheel to bring an element into view as a person scrolls to it.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::element::{self, Rect, viewport_of};
use crate::failure::Result;
use crate::frame::Frame;
use crate::input::Hand;
use crate::poll;
use crate::target::{Element, lost};

/// The most turns of the wheel spent reaching one element.
const TURNS: usize = 4;
const RESTING_POLL: Duration = Duration::from_millis(50);
/// A turn that has not moved the element by then did nothing.
const NOTICE: Duration = Duration::from_millis(300);
/// The longest a turn's scrolling may take to come to rest.
const SETTLE: Duration = Duration::from_millis(1_500);

/// Brings the element into view. The wheel turns first, until its box is in view from top to
/// bottom, so the page sees a person's scrolling instead of a jump with no input before it.
/// `DOM.scrollIntoViewIfNeeded` then does what the wheel cannot, such as scrolling sideways,
/// or reaching a box in another process's frame or in a scrolling element the mouse is not over.
/// `first` is the box and viewport read just before, if there were. Returns them as they are
/// after, and the box the element was last seen resting at: the one in `first`, or where a
/// turn of the wheel left it.
pub(super) fn into_view(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    first: Option<(Option<Rect>, Rect)>,
) -> Result<(Option<Rect>, Rect, Option<Rect>)> {
    let turns = if frame.place.hops.is_empty() {
        TURNS
    } else {
        0
    };
    let (mut known, mut rested) = (first, first.and_then(|(rect, _)| rect));
    let mut turned = false;
    for _ in 0..turns {
        let (rect, viewport) = match known.take() {
            Some(known) => known,
            None => placed(frame, element, None)?,
        };
        let Some(rect) = rect else {
            break;
        };
        let Some(distance) = distance(viewport, rect, hand.aim().y) else {
            break;
        };
        hand.wheel(frame, 0.0, distance)?;
        turned = true;
        let (moved, at) = moved(frame, element, rect)?;
        if !moved {
            break;
        }
        rested = at;
    }
    let scroll = (
        "DOM.scrollIntoViewIfNeeded",
        json!({"backendNodeId": element.node}),
    );
    if let Some((rect, viewport)) = first.filter(|(rect, viewport)| {
        !turned && turns > 0 && rect.is_some_and(|rect| shown(*viewport, rect))
    }) {
        frame.send(scroll.0, scroll.1)?;
        return Ok((rect, viewport, rested));
    }
    let (now, viewport) = placed(frame, element, Some(scroll))?;
    Ok((now, viewport, rested))
}

/// Whether the box is in the viewport edge to edge: `DOM.scrollIntoViewIfNeeded` then scrolls
/// only a box the page clips, and the hit test after it on the same session sees that.
fn shown(viewport: Rect, rect: Rect) -> bool {
    rect.x >= 0.0
        && rect.y >= 0.0
        && rect.x + rect.width <= viewport.width
        && rect.y + rect.height <= viewport.height
}

/// The element's box and its viewport, asked together, after `first` when there is one.
pub(super) fn placed(
    frame: &mut Frame,
    element: &Element,
    first: Option<(&str, Value)>,
) -> Result<(Option<Rect>, Rect)> {
    let metrics = ("Page.getLayoutMetrics", json!({}));
    let (model, metrics) = if let Some(first) = first {
        let [done, model, metrics] =
            frame.together([first, element::box_call(element), metrics])?;
        done.map_err(|failure| lost(element, failure))?;
        (model, metrics)
    } else {
        let [model, metrics] = frame.together([element::box_call(element), metrics])?;
        (model, metrics)
    };
    Ok((element::border_of(element, model)?, viewport_of(metrics?)?))
}

/// How far to scroll down, or up when negative, so the box's middle lands near the middle of
/// the viewport; `aim`, from -1 to 1, moves the landing up to 15% of the viewport either way.
/// `None` when the box is in view from top to bottom or fills the viewport.
fn distance(viewport: Rect, rect: Rect, aim: f64) -> Option<f64> {
    let (top, bottom) = (rect.y, rect.y + rect.height);
    let in_view = top >= 0.0 && bottom <= viewport.height;
    let fills = top <= 0.0 && bottom >= viewport.height;
    let middle = viewport.height * 0.15f64.mul_add(aim, 0.5);
    (!in_view && !fills && !rect.is_empty()).then(|| f64::midpoint(top, bottom) - middle)
}

/// Waits for the element to come to rest after a turn of the wheel; says whether it moved, and
/// where it rests.
fn moved(frame: &mut Frame, element: &Element, before: Rect) -> Result<(bool, Option<Rect>)> {
    let started = Instant::now();
    let mut last = Ok(Some(before));
    poll::until(SETTLE, RESTING_POLL, || {
        let now = element::border(frame, element);
        let resting = now.as_ref().map_or(true, |now| {
            let moved = *now != Some(before);
            last.as_ref().is_ok_and(|last| last == now) && (moved || started.elapsed() > NOTICE)
        });
        last = now;
        resting.then_some(())
    });
    let last = last?;
    Ok((last != Some(before), last))
}

#[cfg(test)]
mod tests {
    use super::distance;
    use crate::element::Rect;

    #[test]
    fn the_wheel_brings_a_box_to_the_middle_only_when_it_is_out_of_view() {
        let viewport = Rect {
            x: 0.0,
            y: 0.0,
            width: 1_000.0,
            height: 800.0,
        };
        let scroll = |y: f64, height: f64, aim: f64| {
            let rect = Rect {
                x: 10.0,
                y,
                width: 100.0,
                height,
            };
            distance(viewport, rect, aim).map(f64::round)
        };
        assert_eq!(scroll(100.0, 40.0, 0.0), None);
        assert_eq!(scroll(-50.0, 2_000.0, 0.0), None);
        assert_eq!(scroll(1_780.0, 40.0, 0.0), Some(1_400.0));
        assert_eq!(scroll(-620.0, 40.0, 1.0), Some(-1_120.0));
        assert_eq!(scroll(780.0, 40.0, -1.0), Some(520.0));
    }
}
