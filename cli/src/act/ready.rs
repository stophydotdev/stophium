//! Waiting until an element can take an action: visible, enabled, holding still, and the first
//! thing under the pointer where the action lands.

use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::scroll;
use crate::element::{self, Rect};
use crate::failure::{Code, Failure, Result};
use crate::frame::{Frame, Viewport};
use crate::input::{Aim, Hand, Point};
use crate::poll;
use crate::target::{Element, lost};

/// How long an action waits for its element before it fails with what blocked it. Tests
/// wait less, as they only check what the failure says.
const TIMEOUT: Duration = Duration::from_millis(if cfg!(test) { 800 } else { 5_000 });
const RETRY: Duration = Duration::from_millis(100);
/// An element holds still when its box is the same this long apart, about three frames.
const STILL: Duration = Duration::from_millis(50);

/// Whether the element is `inner` or holds it, across shadow roots. A field's own `<label>`
/// counts too, unless `inner` is a control of its own inside that label.
const HOLDS: &str = "function (inner) {
  for (let node = inner; node; node = node.parentNode ?? node.host) if (node === this) return true;
  const control = 'a[href], button, input, select, textarea';
  return [...(this.labels ?? [])].some((label) => {
    for (let node = inner; node && node !== label; node = node.parentElement) if (node.matches(control)) return false;
    return label.contains(inner);
  });
}";

/// How an action uses its element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    /// The pointer rests on it.
    Hover,
    /// The pointer presses it, so it must be enabled too.
    Press,
    /// Text goes into it: enabled, editable and not read-only.
    Type,
    /// An option is chosen in it: enabled.
    Choose,
}

/// Waits until the element can be used this way. For [`Use::Hover`] and [`Use::Press`], scrolls
/// it into view with the wheel and returns where the pointer should go.
pub(crate) fn ready(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    purpose: Use,
) -> Result<Option<Point>> {
    let mut blocked = None;
    let ready = poll::until(TIMEOUT, RETRY, || {
        match attempt(frame, hand, element, purpose) {
            Ok(Err(why)) => {
                blocked = Some(why);
                None
            }
            Ok(Ok(point)) => Some(Ok(point)),
            Err(failure) => Some(Err(failure)),
        }
    });
    ready.or_else(|| blocked.map(Err)).unwrap_or(Ok(None))
}

/// Where the pointer can press the element now, without waiting; `None` when something
/// stops it.
pub(crate) fn reachable(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
) -> Result<Option<Point>> {
    Ok(attempt(frame, hand, element, Use::Press)?.ok().flatten())
}

/// One check: the point when the element is ready, else the failure that names what blocks it.
fn attempt(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    purpose: Use,
) -> Result<std::result::Result<Option<Point>, Failure>> {
    let state = element::state(frame, element)?;
    let name = &element.name;
    if !state.visible() {
        return Ok(Err(Failure::new(
            Code::Hidden,
            format!("{name} is not visible"),
        )));
    }
    if purpose != Use::Hover && state.disabled() {
        return Ok(Err(Failure::new(
            Code::Disabled,
            format!("{name} is disabled"),
        )));
    }
    if purpose == Use::Type && !state.editable() {
        return Err(Failure::new(
            Code::NotEditable,
            format!("{name} is a {}, not a text field", state.role),
        ));
    }
    if purpose == Use::Type && state.readonly() {
        return Ok(Err(Failure::new(
            Code::Disabled,
            format!("{name} is read-only"),
        )));
    }
    if matches!(purpose, Use::Type | Use::Choose) {
        return Ok(Ok(None));
    }
    scroll::into_view(frame, hand, element)?;
    frame
        .call(
            "DOM.scrollIntoViewIfNeeded",
            json!({"backendNodeId": element.node}),
        )
        .map_err(|failure| lost(element, failure))?;
    let before = element::border(frame, element)?;
    thread::sleep(STILL);
    let Some(rect) = element::border(frame, element)?.filter(|rect| Some(*rect) == before) else {
        return Ok(Err(Failure::new(
            Code::Timeout,
            format!("{name} is still moving"),
        )));
    };
    let viewport = frame.viewport()?;
    let (Some(aimed), Some(middle)) = (
        visible_point(viewport, rect, hand.aim()),
        visible_point(viewport, rect, Aim::MIDDLE),
    ) else {
        return Ok(Err(Failure::new(
            Code::Hidden,
            format!("{name} is outside the viewport"),
        )));
    };
    if hit(frame, element, aimed, viewport)?.is_none() {
        return Ok(Ok(Some(aimed)));
    }
    Ok(hit(frame, element, middle, viewport)?.map_or(Ok(Some(middle)), Err))
}

/// Checks again, just before the press, that a pointer at `point` still reaches the element:
/// moving the mouse there can open a menu or a tooltip over it.
pub(crate) fn confirm(frame: &mut Frame, element: &Element, point: Point) -> Result<()> {
    let viewport = frame.viewport()?;
    hit(frame, element, point, viewport)?.map_or(Ok(()), Err)
}

/// The point `aim` picks in the part of `rect` inside the viewport, or `None` when no part
/// is. It stays within the middle 80% of that part and at most 32 pixels from its middle, as
/// people press near a control's label even on a wide one.
fn visible_point(viewport: Viewport, rect: Rect, aim: Aim) -> Option<Point> {
    let (left, right) = (rect.x.max(0.0), (rect.x + rect.width).min(viewport.width));
    let (top, bottom) = (rect.y.max(0.0), (rect.y + rect.height).min(viewport.height));
    let reach = |low: f64, high: f64| ((high - low) * 0.4).min(32.0);
    (left < right && top < bottom).then(|| Point {
        x: aim
            .x
            .mul_add(reach(left, right), f64::midpoint(left, right)),
        y: aim
            .y
            .mul_add(reach(top, bottom), f64::midpoint(top, bottom)),
    })
}

/// `None` when a pointer at `point` reaches the element, else what it reaches instead. For a
/// frame in another process, the layers of each process on the way to the tab are checked
/// too: the pointer has to reach each `<iframe>` before it reaches anything inside it.
fn hit(
    frame: &mut Frame,
    element: &Element,
    point: Point,
    viewport: Viewport,
) -> Result<Option<Failure>> {
    let session = frame.place.session.clone();
    let Some(hit) = node_at(frame, &session, point, viewport) else {
        return Ok(Some(nothing(point)));
    };
    if hit != element.node && !holds(frame, element, hit)? {
        return covered(frame, &session, element, hit).map(Some);
    }
    let mut at = point;
    for hop in frame.place.hops.clone().iter().rev() {
        at = frame.through(hop, at)?;
        let outer = frame.viewport_in(&hop.session)?;
        match node_at(frame, &hop.session, at, outer) {
            Some(node) if node == hop.owner => {}
            Some(node) => return covered(frame, &hop.session, element, node).map(Some),
            None => return Ok(Some(nothing(at))),
        }
    }
    Ok(None)
}

/// The node a pointer at `point` reaches in the process `session` reaches.
/// `DOM.getNodeForLocation` takes page coordinates, so the scroll offset is added.
fn node_at(frame: &mut Frame, session: &str, point: Point, viewport: Viewport) -> Option<u64> {
    let params = json!({
        "x": pixel(point.x + viewport.left),
        "y": pixel(point.y + viewport.top),
        "includeUserAgentShadowDOM": false,
        "ignorePointerEventsNone": false,
    });
    let found = frame
        .connection
        .call("DOM.getNodeForLocation", params, Some(session));
    found
        .ok()
        .and_then(|found| found.get("backendNodeId").and_then(Value::as_u64))
}

fn holds(frame: &mut Frame, element: &Element, hit: u64) -> Result<bool> {
    let inner = frame.object(hit)?;
    let holds = frame.call_on(element.node, HOLDS, &[json!({"objectId": inner})])?;
    Ok(holds == Value::Bool(true))
}

fn nothing(point: Point) -> Failure {
    Failure::new(
        Code::Covered,
        format!(
            "nothing takes pointer events at {},{}",
            pixel(point.x),
            pixel(point.y)
        ),
    )
}

fn covered(frame: &mut Frame, session: &str, element: &Element, hit: u64) -> Result<Failure> {
    let described = frame.connection.call(
        "DOM.describeNode",
        json!({"backendNodeId": hit}),
        Some(session),
    )?;
    Ok(Failure::new(
        Code::Covered,
        format!("{} is covered by {}", element.name, start_tag(&described)),
    ))
}

/// `DOM.getNodeForLocation` takes whole pixels.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "viewport coordinates are far inside i64, and CDP takes whole pixels here"
)]
fn pixel(value: f64) -> i64 {
    value.round() as i64
}

/// A `DOM.describeNode` reply as a start tag with its id and class, such as
/// `<div id="cover" class="modal">`.
fn start_tag(described: &Value) -> String {
    let tag = described
        .pointer("/node/localName")
        .and_then(Value::as_str)
        .unwrap_or("node");
    let pairs: Vec<&str> = described
        .pointer("/node/attributes")
        .and_then(Value::as_array)
        .map_or_default(|attributes| attributes.iter().filter_map(Value::as_str).collect());
    let shown: String = pairs
        .chunks(2)
        .filter_map(|pair| match pair {
            [name @ ("id" | "class"), value] => Some(format!(" {name}={value:?}")),
            _ => None,
        })
        .collect();
    format!("<{tag}{shown}>")
}
