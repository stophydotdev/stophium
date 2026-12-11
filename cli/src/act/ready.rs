//! Waiting until an element can take an action: visible, enabled, in view, holding still, and
//! the first thing under the pointer where the action lands.

use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::scroll::{into_view, placed};
use crate::element::{self, Rect};
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::{Hand, Point};
use crate::poll;
use crate::target::Element;

/// How long an action waits for its element before it fails with what blocked it. Tests
/// wait less, as they only check what the failure says.
const TIMEOUT: Duration = Duration::from_millis(if cfg!(test) { 800 } else { 5_000 });
const RETRY: Duration = Duration::from_millis(100);
/// An element that moved since its first read holds still once its box is the same this long
/// apart, about three frames.
const STILL: Duration = Duration::from_millis(50);
/// The aim at an element's middle.
const MIDDLE: Point = Point { x: 0.0, y: 0.0 };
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

/// Where the pointer goes to use an element, and the viewport of the element's frame then.
#[derive(Clone, Copy)]
pub(super) struct Aim {
    pub(super) at: Point,
    pub(super) viewport: Rect,
}

/// How an action uses its element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    /// The pointer rests on it.
    Hover,
    /// The pointer presses it, so it must be enabled too.
    Press,
    /// Text goes into it: enabled, editable and not read-only.
    Type,
    /// An option is chosen in it: enabled.
    Choose,
}

/// What to do to set a slider or a spin button, which take keys, not text.
const SLIDER: &str = "It takes keys: `focus <ref>`, then `press ArrowRight` or `ArrowLeft` a step \
    at a time, or `Home` or `End`, until its value reads right.";

/// Waits until the element can be used this way. For [`Use::Hover`] and [`Use::Press`], scrolls
/// it into view with the wheel and returns where the pointer should go.
pub(super) fn ready(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    purpose: Use,
) -> Result<Option<Aim>> {
    let mut blocked = None;
    let ready = poll::until(TIMEOUT, RETRY, || {
        match attempt(frame, hand, element, purpose) {
            Ok(Err(why)) => {
                blocked = Some(why);
                None
            }
            outcome => Some(outcome.and_then(|ready| ready)),
        }
    });
    ready.or_else(|| blocked.map(Err)).unwrap_or(Ok(None))
}

/// One check, without waiting: the point when the element is ready, else the failure that
/// names what blocks it.
pub(super) fn attempt(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    purpose: Use,
) -> Result<std::result::Result<Option<Aim>, Failure>> {
    let (state, seen, ratio) = element::placed(frame, element)?;
    if frame.in_tab_session() {
        hand.know_scale(ratio);
    }
    let name = &element.name;
    let blocked = |code, why: &str| Ok(Err(Failure::new(code, format!("{name} {why}"))));
    if !state.visible() {
        return blocked(Code::Hidden, "is not visible");
    }
    if purpose != Use::Hover && state.disabled() {
        return blocked(Code::Disabled, "is disabled");
    }
    if purpose == Use::Type && !state.editable() {
        let message = format!("{name} is a {}, not a text field", state.role);
        let failure = Failure::new(Code::NotEditable, message);
        return Err(match state.role.as_str() {
            "slider" | "spinbutton" => failure.advising(SLIDER),
            _ => failure,
        });
    }
    if purpose == Use::Type && state.readonly() {
        return blocked(Code::Disabled, "is read-only");
    }
    if matches!(purpose, Use::Type | Use::Choose) {
        return Ok(Ok(None));
    }
    let first = Some((state.rect, seen));
    let (mut now, mut viewport, rested) = into_view(frame, hand, element, first)?;
    if now != rested {
        let before = now;
        thread::sleep(STILL);
        (now, viewport) = placed(frame, element, None)?;
        now = now.filter(|rect| Some(*rect) == before);
    }
    let Some(rect) = now else {
        return blocked(Code::Timeout, "is still moving");
    };
    let aimed = visible_point(viewport, rect, hand.aim());
    let (Some(aimed), Some(middle)) = (aimed, visible_point(viewport, rect, MIDDLE)) else {
        return blocked(Code::Hidden, "is outside the viewport");
    };
    if hit(frame, element, aimed, viewport)?.is_none() {
        return Ok(Ok(Some(Aim {
            at: aimed,
            viewport,
        })));
    }
    let middle = Aim {
        at: middle,
        viewport,
    };
    Ok(hit(frame, element, middle.at, viewport)?.map_or(Ok(Some(middle)), Err))
}

/// Checks again, just before the press, that a pointer where `aim` points still reaches the
/// element, in the viewport the aim was taken in.
pub(super) fn confirm(frame: &mut Frame, element: &Element, aim: Aim) -> Result<()> {
    hit(frame, element, aim.at, aim.viewport)?.map_or(Ok(()), Err)
}

/// The point `aim`, from [`Hand::aim`], picks in the part of `rect` inside the viewport, or `None` when no part
/// is. It stays within the middle 80% of that part and at most 32 pixels from its middle, as
/// people press near a control's label even on a wide one.
fn visible_point(viewport: Rect, rect: Rect, aim: Point) -> Option<Point> {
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
    viewport: Rect,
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
fn node_at(frame: &mut Frame, session: &str, point: Point, viewport: Rect) -> Option<u64> {
    let params = json!({
        "x": pixel(point.x + viewport.x),
        "y": pixel(point.y + viewport.y),
        "includeUserAgentShadowDOM": false,
        "ignorePointerEventsNone": false,
    });
    let found = frame
        .connection
        .call("DOM.getNodeForLocation", params, Some(session));
    found.ok()?.get("backendNodeId")?.as_u64()
}

fn holds(frame: &mut Frame, element: &Element, hit: u64) -> Result<bool> {
    let inner = json!({"objectId": frame.object(hit)?});
    Ok(frame.call_on(element.node, HOLDS, &[inner])? == Value::Bool(true))
}

fn nothing(point: Point) -> Failure {
    let (x, y) = (pixel(point.x), pixel(point.y));
    Failure::new(
        Code::Covered,
        format!("nothing takes pointer events at {x},{y}"),
    )
}

/// Names what covers the element by its start tag with its id and class, such as
/// `<div id="cover" class="modal">`.
fn covered(frame: &mut Frame, session: &str, element: &Element, hit: u64) -> Result<Failure> {
    let params = json!({"backendNodeId": hit});
    let described = frame
        .connection
        .call("DOM.describeNode", params, Some(session))?;
    let tag = crate::cdp::text(&described, "/node/localName");
    let attributes: Vec<&str> = described
        .pointer("/node/attributes")
        .and_then(Value::as_array)
        .map_or_default(|attributes| attributes.iter().filter_map(Value::as_str).collect());
    let shown: String = attributes
        .chunks(2)
        .filter_map(|pair| match pair {
            [name @ ("id" | "class"), value] => Some(format!(" {name}={value:?}")),
            _ => None,
        })
        .collect();
    let tag = tag.unwrap_or("node");
    let message = format!("{} is covered by <{tag}{shown}>", element.name);
    Ok(Failure::new(Code::Covered, message))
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
