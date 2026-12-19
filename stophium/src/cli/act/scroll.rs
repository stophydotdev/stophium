//! Turning the wheel: to bring an element into view as a person scrolls to it, and round
//! after round to load an infinite feed until the page stops getting taller. The page's size
//! comes from `Page.getLayoutMetrics`, so no script runs.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cdp::element::{self, Rect, viewport_of};
use crate::cdp::frame::Frame;
use crate::cdp::input::Hand;
use crate::cdp::target::{Element, lost};
use crate::cli::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::poll;

/// The most turns of the wheel spent reaching one element.
const TURNS: usize = 4;
const RESTING_POLL: Duration = Duration::from_millis(50);
/// A turn that has not moved the element by then did nothing.
const NOTICE: Duration = Duration::from_millis(300);
/// The longest a turn's scrolling may take to come to rest.
const SETTLE: Duration = Duration::from_millis(1_500);

const GROWING_POLL: Duration = Duration::from_millis(100);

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

/// How `scroll --until-end` is bounded.
#[derive(clap::Args)]
pub(crate) struct Rounds {
    /// With --until-end: the most rounds to scroll.
    #[arg(long, default_value_t = 50, conflicts_with = "direction")]
    max: usize,
    /// With --until-end: how long the page may stay the same height before it counts as the
    /// end, such as 1.5s or 500ms.
    #[arg(long, default_value = "1.5s", value_parser = duration, conflicts_with = "direction")]
    idle: Duration,
}

fn duration(text: &str) -> std::result::Result<Duration, String> {
    let (number, unit) = match text.strip_suffix("ms") {
        Some(number) => (number, 0.001),
        None => (text.strip_suffix('s').unwrap_or(text), 1.0),
    };
    let seconds = number
        .trim()
        .parse::<f64>()
        .ok()
        .map(|number| number * unit);
    seconds
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .ok_or_else(|| format!("`{text}` is not a duration such as 1.5s or 500ms"))
}

/// How tall the page is, and how much of it is left below the viewport, in CSS pixels.
#[derive(Clone, Copy)]
struct Extent {
    height: f64,
    left: f64,
}

fn extent(frame: &mut Frame) -> Result<Extent> {
    let metrics = frame.top_call("Page.getLayoutMetrics", json!({}))?;
    let size = |pointer: &str| {
        let size = metrics.pointer(pointer).and_then(Value::as_f64);
        size.ok_or_else(|| Failure::new(Code::Protocol, "Page.getLayoutMetrics returned no size"))
    };
    let (top, view) = (
        size("/cssLayoutViewport/pageY")?,
        size("/cssLayoutViewport/clientHeight")?,
    );
    let height = size("/cssContentSize/height")?;
    Ok(Extent {
        height,
        left: height - top - view,
    })
}

/// Turns the wheel down to the bottom of the page, then waits `rounds.idle` for it to grow;
/// again while it does. Stops at the first round where it does not, with the bottom in view, or
/// after `rounds.max` rounds.
pub(super) fn until_end(frame: &mut Frame, hand: &mut Hand, rounds: &Rounds) -> Result<Output> {
    let first = extent(frame)?;
    let (mut now, mut turned, mut reached) = (first, 0, false);
    while turned < rounds.max && !reached {
        turned += 1;
        hand.wheel(frame, 0.0, now.left.max(1.0))?;
        let (after, grew) = settle(frame, now.height, rounds.idle)?;
        reached = !grew && after.left < 1.0;
        now = after;
    }
    let verdict = if reached {
        "reached the end".to_owned()
    } else {
        format!(
            "stopped at --max {} rounds, so there may be more",
            rounds.max
        )
    };
    let plural = if turned == 1 { "" } else { "s" };
    let (from, to) = (first.height, now.height);
    let text = format!(
        "scrolled {turned} round{plural}: the page grew from {from:.0}px to {to:.0}px; {verdict}"
    );
    Ok(Output {
        json: json!({
            "action": text,
            "rounds": turned,
            "reached_end": reached,
            "height_before": from,
            "height": to,
            "mouse": {"x": hand.mouse.x, "y": hand.mouse.y},
        }),
        text,
    })
}

/// Waits up to `idle` for the page to grow past `height`. Gives the page as it is then, and
/// whether it grew.
fn settle(frame: &mut Frame, height: f64, idle: Duration) -> Result<(Extent, bool)> {
    let mut now = None;
    let grown = poll::until(idle, GROWING_POLL, || {
        let sample = extent(frame);
        let grew = sample
            .as_ref()
            .map_or(true, |sample| sample.height > height);
        now = Some(sample);
        grew.then_some(())
    });
    Ok((now.unwrap_or_else(|| extent(frame))?, grown.is_some()))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::{distance, duration};
    use crate::cdp::element::Rect;
    use crate::cli::testing::{Session, run};

    /// 20 more 100px items each time the page is scrolled near its bottom, up to 200, after a
    /// delay like a network's.
    const FEED: &str = "<body style=margin:0><div id=feed></div><script>
      let count = 0;
      function more() {
        for (let i = 0; i < 20 && count < 200; i++) {
          const item = document.createElement('p');
          item.style.cssText = 'height:100px;margin:0';
          item.textContent = 'item ' + ++count;
          feed.append(item);
        }
      }
      more();
      addEventListener('scroll', () => {
        if (innerHeight + scrollY >= document.documentElement.scrollHeight - 300) setTimeout(more, 150);
      });
    </script>";

    #[test]
    fn durations_take_seconds_or_milliseconds() {
        assert_eq!(duration("1.5s"), Ok(Duration::from_millis(1_500)));
        assert_eq!(duration("400ms"), Ok(Duration::from_millis(400)));
        assert_eq!(duration("2"), Ok(Duration::from_secs(2)));
        assert!(duration("soon").is_err() && duration("-1s").is_err());
    }

    #[test]
    fn scrolling_to_the_end_loads_the_whole_feed_and_the_limit_stops_it_early() {
        let session = Session::open(FEED);
        let feed = || session.eval("document.querySelectorAll('#feed p').length");
        let words = ["scroll", "--until-end", "--max", "2", "--idle", "1s"];
        let limited = run(&session.context, &words).unwrap();
        assert_eq!(limited.json["reached_end"], false);
        assert_eq!(limited.json["rounds"], 2);
        assert!(feed().as_u64() < Some(200));

        let done = run(
            &session.context,
            &["scroll", "--until-end", "--idle", "700ms"],
        )
        .unwrap();
        assert_eq!(done.json["reached_end"], true, "{}", done.text);
        assert_eq!(feed(), 200);
        assert_eq!(done.json["height"], json!(20_000.0));
    }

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
