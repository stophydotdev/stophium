//! Waiting for the page to settle from an action: for the requests it started to end, and for
//! its DOM to hold still, as the watch in the isolated world tells.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::heard::{Heard, Leaving};
use super::{CHURN, FRAMES, MARGIN, REQUESTS, SPELL, Seen, Watch};
use crate::cdp::text;
use crate::failure::Result;
use crate::frame::Frame;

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

    /// One step: waits for the requests the action started to end, or for the page to hold
    /// still; says whether to go on. Stops once the tab goes to another document, the requests
    /// pass [`REQUESTS`], or the page keeps changing past [`CHURN`] after they ended.
    pub(super) fn step(&mut self, watch: &Watch, frame: &mut Frame) -> Result<bool> {
        if self.heard.leaving != Leaving::No {
            return Ok(false);
        }
        if !self.heard.requests.is_empty() {
            let left = REQUESTS.saturating_sub(self.acted.elapsed());
            self.heard.until(frame, left, Heard::finished)?;
            self.calm = Instant::now();
            return Ok(self.heard.requests.is_empty());
        }
        let left = CHURN.saturating_sub(self.calm.elapsed());
        if left.is_zero() {
            return Ok(false);
        }
        let read = self.still(watch, frame, left.min(SPELL));
        self.heard.until(frame, Duration::ZERO, |_| false)?;
        let quiet = read.still && self.heard.requests.is_empty();
        self.read = Some(read);
        Ok(!quiet)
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
    /// [`FRAMES`] animation frames and the task turn after them and, while the watch's `react` from the end of the action
    /// has not passed, until the DOM changed more than [`MARGIN`] after that end, as a page
    /// answering typing does. Says what the watch saw: the page changed, with the text it
    /// showed, scrolled, took typing and nothing else, or did nothing. A document that is gone,
    /// as when its frame loaded another, counts as one that changed and holds still.
    fn still(&self, watch: &Watch, frame: &mut Frame, limit: Duration) -> Read {
        let wait = json!({"typing": watch.typed, "frames": FRAMES,
            "acted": self.acted.elapsed().as_millis(), "react": watch.react.as_millis(),
            "margin": MARGIN.as_millis(), "limit": limit.as_millis()});
        let read = frame.evaluate(&format!("globalThis.stophiumWatch?.settle({wait}) ?? null"));
        let read = read.unwrap_or_default();
        let shown = text(&read, "/shown").unwrap_or_default().to_owned();
        let seen = match text(&read, "/seen") {
            Some("scrolled") => Seen::Scrolled,
            Some("typed") => Seen::Typed,
            Some("unchanged") => Seen::Unchanged,
            _ => Seen::Changed(shown),
        };
        let still = read.get("still").and_then(Value::as_bool).unwrap_or(true);
        Read { seen, still }
    }
}
