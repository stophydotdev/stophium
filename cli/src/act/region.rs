//! Scrolling inside an element, as a person turns the wheel with the mouse over it: a few
//! notches, or round after round to its end while noting each line of text it shows, so a list
//! that draws only the rows in view still reads whole.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::perform::point;
use super::ready::Use;
use super::scroll::Rounds;
use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::{Hand, NOTCH};
use crate::poll;
use crate::target::{Element, lost};

/// Where the element is scrolled to, how far it scrolls, how much of it shows, and its text.
const REGION: &str = "function () {
  return [this.scrollTop, this.scrollHeight, this.clientHeight, this.innerText];
}";
const POLL: Duration = Duration::from_millis(50);
/// A turn has come to rest once the element has held still this long.
const STILL: Duration = Duration::from_millis(300);
/// The most rounds `--until-end` scrolls an element unless told.
const ROUNDS: usize = 200;
/// The most characters of the lines `--until-end` prints.
const SHOWN: usize = 40_000;
/// What `--until-end` says when a turn moved the element farther than it shows.
const GAPS: &str = ", but a turn moved it farther than it shows, so lines may be missing";

/// Moves the mouse over the element, then turns the wheel `dx`, `dy` there.
pub(super) fn wheel(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    (dx, dy): (f64, f64),
) -> Result<String> {
    over(frame, hand, element)?;
    hand.wheel(frame, dx, dy)?;
    Ok(format!("turned the wheel {dx},{dy} over {}", element.name))
}

/// Scrolls the element down round after round until it stops at its end and does not grow
/// within `rounds.idle`, or `rounds.max` rounds, [`ROUNDS`] by default; an element already at
/// its end is given `rounds.idle` to grow first. Each round turns the wheel under half of what
/// the element shows, in whole notches where a notch fits in that, else by fewer pixels, as a
/// trackpad scrolls, so even a turn that runs into the next skips no line. Prints each line
/// of text it showed on the way, in order, once, and says when a turn moved the element
/// farther than it shows, as a page that scrolls on its own can, so lines may be missing.
pub(super) fn to_end(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    rounds: &Rounds,
) -> Result<Output> {
    over(frame, hand, element)?;
    let mut now = region(frame, element)?;
    let mut lines = Lines::default();
    lines.add(&now.text);
    if now.at_end() {
        now = rest(frame, element, &now, (0.0, rounds.idle))?;
        lines.add(&now.text);
    }
    let most = rounds.max.unwrap_or(ROUNDS);
    let (mut turned, mut ended, mut stuck, mut whole) = (0, now.at_end(), false, true);
    while turned < most && !ended && !stuck {
        turned += 1;
        let notches = (now.shown * 0.45 / NOTCH).floor() * NOTCH;
        let turn = if notches > 0.0 {
            hand.wheel(frame, 0.0, notches)?;
            notches
        } else {
            let pixels = (now.shown * 0.45).floor().max(1.0);
            hand.wheel_by(frame, pixels)?;
            pixels
        };
        let after = rest(frame, element, &now, (turn, rounds.idle))?;
        lines.add(&after.text);
        whole &= after.top - now.top <= now.shown;
        (stuck, ended) = (after.top <= now.top, after.at_end());
        now = after;
    }
    let verdict = match (ended, stuck) {
        (true, _) => "reached its end".to_owned(),
        (false, true) => "the wheel did not move it".to_owned(),
        (false, false) => format!("stopped at --max {most}, so there may be more"),
    };
    let gaps = if whole { "" } else { GAPS };
    let head = format!(
        "scrolled {} {turned} rounds and {verdict}{gaps}; the lines it showed:",
        element.name
    );
    let text = lines.shown(&head);
    let json = json!({"action": head, "rounds": turned, "reached_end": ended, "complete": whole,
        "lines": lines.all});
    Ok(Output { text, json })
}

/// Puts the mouse over the element, scrolled into view.
fn over(frame: &mut Frame, hand: &mut Hand, element: &Element) -> Result<()> {
    let at = point(frame, hand, element, Use::Hover)?.at;
    let to = frame.in_tab(at)?;
    hand.move_to(frame, to)
}

/// The element as one round of scrolling leaves it.
struct Region {
    top: f64,
    height: f64,
    shown: f64,
    text: String,
}

impl Region {
    fn at_end(&self) -> bool {
        self.top + self.shown >= self.height - 1.0
    }
}

fn region(frame: &mut Frame, element: &Element) -> Result<Region> {
    let read = frame.call_on(element.node, REGION, &[]);
    let read = read.map_err(|failure| lost(element, failure))?;
    let number = |at: usize| read.get(at).and_then(Value::as_f64);
    let (Some(top), Some(height), Some(shown)) = (number(0), number(1), number(2)) else {
        let message = format!("{} has no scroll position", element.name);
        return Err(Failure::new(Code::NotEditable, message));
    };
    let text = read.get(3).and_then(Value::as_str).unwrap_or_default();
    Ok(Region {
        top,
        height,
        shown,
        text: text.to_owned(),
    })
}

/// The element once a turn of the wheel of `turn` pixels has come to rest: it got there, or
/// held still for [`STILL`]; and at its end, it was given `idle` more to grow, as a feed that
/// loads more does.
fn rest(
    frame: &mut Frame,
    element: &Element,
    before: &Region,
    (turn, idle): (f64, Duration),
) -> Result<Region> {
    let target = (before.top + turn).min(before.height - before.shown);
    let mut last = region(frame, element)?;
    let mut since = Instant::now();
    let rested = poll::until(idle.max(STILL * 4), POLL, || {
        let now = match region(frame, element) {
            Ok(now) => now,
            Err(failure) => return Some(Err(failure)),
        };
        if moved(&now, &last) {
            since = Instant::now();
        }
        last = now;
        let there = (last.top - target).abs() < 1.0 || since.elapsed() >= STILL;
        let grown = last.height > before.height;
        (there && (!last.at_end() || grown || since.elapsed() >= idle)).then_some(Ok(()))
    });
    rested.transpose()?;
    Ok(last)
}

/// Whether the element scrolled or grew between two reads.
fn moved(now: &Region, last: &Region) -> bool {
    (now.top - last.top).abs() > 0.5 || (now.height - last.height).abs() > 0.5
}

/// The lines of text a region showed, each once, in the order they first showed.
#[derive(Default)]
struct Lines {
    all: Vec<String>,
    seen: HashSet<String>,
}

impl Lines {
    fn add(&mut self, text: &str) {
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        let new: Vec<String> = lines
            .filter(|line| self.seen.insert((*line).to_owned()))
            .map(str::to_owned)
            .collect();
        self.all.extend(new);
    }

    /// `head`, then the lines, up to [`SHOWN`] characters of them and a count of the rest.
    fn shown(&self, head: &str) -> String {
        let mut used = 0;
        let kept: Vec<&str> = self
            .all
            .iter()
            .map(String::as_str)
            .take_while(|line| {
                used += line.chars().count() + 1;
                used <= SHOWN
            })
            .collect();
        let cut = self.all.len() - kept.len();
        let more = (cut > 0).then(|| format!("… {cut} more lines cut"));
        [head]
            .into_iter()
            .chain(kept)
            .chain(more.as_deref())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::{Session, run};

    /// A list of 100 rows that draws only the ten in view, as a log viewer does.
    const VIRTUAL: &str = "<div id=list style='height:200px;overflow:auto;position:relative'>
      <div id=space style='height:2000px'></div></div><script>
      const draw = () => {
        const first = Math.floor(list.scrollTop / 20);
        space.innerHTML = Array.from({length: 10}, (_, n) => first + n).filter(n => n < 100)
          .map(n => `<div style='position:absolute;top:${n * 20}px'>row ${n}</div>`).join('');
      };
      list.onscroll = draw;
      draw();
    </script>";

    /// A list 40 pixels high of 20-pixel rows that draws only those in view, with one row until
    /// a moment after it loads; it notes each wheel event's `deltaY`.
    const SHORT: &str = "<div id=list style='height:40px;overflow:auto;position:relative'>
      <div id=space></div></div><script>
      let count = 1; const wheels = [];
      const draw = () => {
        space.style.height = count * 20 + 'px';
        const first = Math.floor(list.scrollTop / 20);
        space.innerHTML = [first, first + 1, first + 2].filter(n => n < count)
          .map(n => `<div style='position:absolute;top:${n * 20}px'>row ${n}</div>`).join('');
      };
      list.onscroll = draw;
      list.onwheel = event => {
        wheels.push(event.deltaY);
        list.dataset.wheels = JSON.stringify(wheels);
      };
      draw();
      setTimeout(() => { count = 30; draw(); }, 400);
    </script>";

    #[test]
    fn until_end_waits_for_a_region_at_its_end_and_skips_no_row_of_a_short_one() {
        let session = Session::open(SHORT);
        let words = ["scroll", "#list", "down", "--until-end", "--idle", "1s"];
        let read = run(&session.context, &words).unwrap();
        assert_eq!(
            (&read.json["reached_end"], &read.json["complete"]),
            (&true.into(), &true.into()),
            "{}",
            read.text
        );
        let rows: Vec<String> = (0..30).map(|n| format!("row {n}")).collect();
        assert_eq!(read.json["lines"], serde_json::json!(rows), "{}", read.text);
        let wheels = session.eval("JSON.parse(list.dataset.wheels)");
        let deltas = wheels.as_array().unwrap().iter();
        let deltas = deltas.filter_map(serde_json::Value::as_f64);
        assert!(
            deltas.clone().count() > 0
                && deltas.into_iter().all(|delta| delta > 0.0 && delta < 40.0),
            "no turn passes more than the list shows: {wheels}"
        );
    }

    #[test]
    fn the_wheel_scrolls_inside_an_element_and_reads_every_row_it_passes() {
        let session = Session::open(VIRTUAL);
        let turned = run(&session.context, &["scroll", "#list", "down", "200"]).unwrap();
        assert!(
            turned.text.starts_with("the page changed: \"row "),
            "{}",
            turned.text
        );
        assert!(session.eval("list.scrollTop").as_f64() > Some(0.0));

        let up = run(&session.context, &["scroll", "#list", "up", "--until-end"]).unwrap_err();
        assert_eq!(
            up.code,
            crate::failure::Code::Usage,
            "--until-end scrolls down"
        );
        let read = run(
            &session.context,
            &["scroll", "#list", "down", "--until-end"],
        )
        .unwrap();
        assert_eq!(read.json["reached_end"], true, "{}", read.text);
        let lines = read.json["lines"].as_array().unwrap();
        let last = lines.last().and_then(|line| line.as_str());
        assert_eq!(last, Some("row 99"), "{}", read.text);
        let rows: Vec<_> = lines
            .iter()
            .filter_map(|line| line.as_str()?.strip_prefix("row "))
            .collect();
        let first: usize = rows[0].parse().unwrap();
        assert_eq!(
            rows.len(),
            100 - first,
            "each row once, none skipped: {}",
            read.text
        );
    }
}
