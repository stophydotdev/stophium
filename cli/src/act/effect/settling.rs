//! Waiting for the page to settle from an action: for the requests it started to end, and for
//! its DOM to hold still, as the watch in the isolated world tells.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::heard::{Heard, Leaving};
use super::{CHURN, FRAMES, MARGIN, REQUESTS, SPELL, Seen, Watch};
use crate::cdp::text;
use crate::failure::{Code, Result};
use crate::frame::Frame;

/// How much longer than its own wait a read in the isolated world may take to answer: the
/// animation frame it ends on, which a page that hides gets from a timer instead.
const LATE: Duration = Duration::from_millis(150);

/// What the watch saw the action do inside the document, and whether the page then held still.
pub(super) struct Read {
    pub(super) seen: Seen,
    pub(super) still: bool,
}

/// Where settling stands: what Chromium said, what the watch saw last, when the action ended,
/// and when the requests it started last ended.
pub(super) struct Settling {
    pub(super) heard: Heard,
    pub(super) read: Option<Read>,
    acted: Instant,
    calm: Instant,
}

impl Settling {
    /// Settling from an action that just ended, with what Chromium said about it so far.
    pub(super) fn begin(watch: &Watch, frame: &mut Frame) -> Result<Self> {
        let mut heard = Heard::new(watch.tab.clone());
        heard.until(frame, Duration::ZERO, |_| false)?;
        let acted = Instant::now();
        Ok(Self {
            heard,
            read: None,
            acted,
            calm: acted,
        })
    }

    /// One step: waits for the requests the action started to end, reading what the page
    /// shows meanwhile, or for the page to hold still; says whether to go on. Stops once the
    /// tab goes to another document, the requests pass [`REQUESTS`], after a last read, or the
    /// page keeps changing past [`CHURN`] after they ended.
    pub(super) fn step(&mut self, watch: &Watch, frame: &mut Frame) -> Result<bool> {
        if self.heard.leaving != Leaving::No {
            return Ok(false);
        }
        if !self.heard.requests.is_empty() {
            return self.pending(watch, frame);
        }
        let left = CHURN.saturating_sub(self.calm.elapsed());
        if left.is_zero() {
            return Ok(false);
        }
        let read = self.still(watch, frame, (left.min(SPELL), left));
        self.heard.until(frame, Duration::ZERO, |_| false)?;
        let quiet = read.still && self.heard.requests.is_empty();
        self.read = Some(read);
        Ok(!quiet)
    }

    /// Waits for the requests the action started to end, up to [`SPELL`]; while they run, reads
    /// what the page shows. Says whether to go on: not once they pass [`REQUESTS`].
    fn pending(&mut self, watch: &Watch, frame: &mut Frame) -> Result<bool> {
        let left = REQUESTS.saturating_sub(self.acted.elapsed());
        self.heard.until(frame, left.min(SPELL), Heard::finished)?;
        if self.heard.finished() {
            self.calm = Instant::now();
            return Ok(true);
        }
        self.read = Some(self.still(watch, frame, (Duration::ZERO, left)));
        Ok(left > SPELL)
    }

    /// How long ago the action ended.
    pub(super) fn since(&self) -> Duration {
        self.acted.elapsed()
    }

    /// Whether the page held still once the requests the action started ended.
    pub(super) fn settled(&self) -> bool {
        self.read.as_ref().is_some_and(|read| read.still) && self.heard.requests.is_empty()
    }

    /// Waits in the isolated world, up to `limit`, until the page has held still for
    /// [`FRAMES`] animation frames and the task turn after them and, while the watch's `react`
    /// from the end of the action has not passed, until the DOM changed more than [`MARGIN`]
    /// after that end, as a page answering typing does. Says what the watch saw: the page
    /// changed, with the text it showed, scrolled, took typing and nothing else, or did
    /// nothing. A document that is gone, as when its frame loaded another, counts as one that
    /// changed and holds still. A page too busy to answer within `budget`, the time settling
    /// has left, and [`LATE`] is still changing, showing what it showed at the last read.
    fn still(
        &self,
        watch: &Watch,
        frame: &mut Frame,
        (limit, budget): (Duration, Duration),
    ) -> Read {
        let wait = json!({"typing": watch.typed, "frames": FRAMES,
            "acted": self.acted.elapsed().as_millis(), "react": watch.react.as_millis(),
            "margin": MARGIN.as_millis(), "limit": limit.as_millis()});
        let asked = format!("globalThis.stophiumWatch?.settle({wait}) ?? null");
        let read = match frame.evaluate_for(&asked, budget.max(limit) + LATE) {
            Err(failure) if failure.code == Code::Timeout => {
                let last = self.read.as_ref().map(|read| read.seen.clone());
                let seen = last.unwrap_or_else(|| Seen::Changed(String::new()));
                return Read { seen, still: false };
            }
            read => read.unwrap_or_default(),
        };
        let still = read.get("still").and_then(Value::as_bool).unwrap_or(true);
        Read {
            seen: seen(&read),
            still,
        }
    }
}

/// What a watch's read says it saw.
pub(super) fn seen(read: &Value) -> Seen {
    let shown = text(read, "/shown").unwrap_or_default().to_owned();
    match text(read, "/seen") {
        Some("scrolled") => Seen::Scrolled,
        Some("typed") => Seen::Typed,
        Some("unchanged") => Seen::Unchanged,
        _ => Seen::Changed(shown),
    }
}
