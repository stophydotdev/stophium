//! Scrolling an infinite feed to its end: turn the wheel, round after round, until the page
//! stops getting taller. The page's size comes from `Page.getLayoutMetrics`, so no script runs.

use std::time::Duration;

use serde_json::{Value, json};

use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::Hand;
use crate::poll;

const POLL: Duration = Duration::from_millis(100);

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
    number
        .trim()
        .parse::<f64>()
        .ok()
        .and_then(|number| Duration::try_from_secs_f64(number * unit).ok())
        .ok_or_else(|| format!("`{text}` is not a duration such as 1.5s or 500ms"))
}

/// How far the page is scrolled, how much of it shows, and how tall it is, in CSS pixels.
#[derive(Clone, Copy)]
struct Extent {
    top: f64,
    view: f64,
    height: f64,
}

impl Extent {
    fn left(self) -> f64 {
        self.height - self.top - self.view
    }
}

fn extent(frame: &mut Frame) -> Result<Extent> {
    let metrics = frame.top_call("Page.getLayoutMetrics", json!({}))?;
    let size = |pointer: &str| {
        metrics
            .pointer(pointer)
            .and_then(Value::as_f64)
            .ok_or_else(|| Failure::new(Code::Protocol, "Page.getLayoutMetrics returned no size"))
    };
    Ok(Extent {
        top: size("/cssLayoutViewport/pageY")?,
        view: size("/cssLayoutViewport/clientHeight")?,
        height: size("/cssContentSize/height")?,
    })
}

/// Turns the wheel down to the bottom of the page, then waits `rounds.idle` for it to grow;
/// again while it does. Stops at the first round where it does not, with the bottom in view, or
/// after `rounds.max` rounds.
pub(super) fn until_end(frame: &mut Frame, hand: &mut Hand, rounds: &Rounds) -> Result<Output> {
    let first = extent(frame)?;
    let mut now = first;
    let (mut turned, mut reached) = (0, false);
    while turned < rounds.max && !reached {
        turned += 1;
        hand.wheel(frame, 0.0, now.left().max(1.0))?;
        let (after, grew) = settle(frame, now.height, rounds.idle)?;
        reached = !grew && after.left() < 1.0;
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
    let text = format!(
        "scrolled {turned} round{plural}: the page grew from {:.0}px to {:.0}px; {verdict}",
        first.height, now.height
    );
    Ok(Output {
        json: json!({
            "action": text,
            "rounds": turned,
            "reached_end": reached,
            "height_before": first.height,
            "height": now.height,
            "mouse": {"x": hand.mouse.x, "y": hand.mouse.y},
        }),
        text,
    })
}

/// Waits up to `idle` for the page to grow past `height`. Gives the page as it is then, and
/// whether it grew.
fn settle(frame: &mut Frame, height: f64, idle: Duration) -> Result<(Extent, bool)> {
    let mut now = None;
    let grown = poll::until(idle, POLL, || {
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

    use super::duration;
    use crate::batch::Line;
    use crate::commands::{self, Output};
    use crate::input::Pace;
    use crate::launch::Options;
    use crate::testing::{Session, data_url, options};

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

    fn scroll_to_end(session: &Session, args: &[&str]) -> Output {
        let words: Vec<String> = ["scroll"]
            .iter()
            .chain(args)
            .map(|word| (*word).to_owned())
            .collect();
        let line = Line::parse(&words).unwrap();
        crate::session_command(line.command, &session.context).unwrap()
    }

    fn feed(session: &Session) -> u64 {
        session
            .eval("document.querySelectorAll('#feed p').length")
            .as_u64()
            .unwrap()
    }

    #[test]
    fn durations_take_seconds_or_milliseconds() {
        assert_eq!(duration("1.5s"), Ok(Duration::from_millis(1_500)));
        assert_eq!(duration("400ms"), Ok(Duration::from_millis(400)));
        assert_eq!(duration("2"), Ok(Duration::from_secs(2)));
        assert!(duration("soon").is_err() && duration("-1s").is_err());
    }

    #[test]
    fn scrolling_to_the_end_loads_the_whole_feed_and_the_limit_stops_it_early() {
        let session = Session::new();
        let fast = Options {
            pace: Pace::Fast,
            ..options()
        };
        commands::open(&session.context, &data_url(FEED), &fast, Duration::ZERO).unwrap();
        let limited = scroll_to_end(&session, &["--until-end", "--max", "2", "--idle", "1s"]);
        assert_eq!(limited.json["reached_end"], false);
        assert_eq!(limited.json["rounds"], 2);
        assert!(feed(&session) < 200);

        let done = scroll_to_end(&session, &["--until-end", "--idle", "700ms"]);
        assert_eq!(done.json["reached_end"], true, "{}", done.text);
        assert_eq!(feed(&session), 200);
        assert_eq!(done.json["height"], json!(20_000.0));
    }
}
