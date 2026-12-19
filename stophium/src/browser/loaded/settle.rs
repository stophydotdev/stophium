//! A page not readable yet at `DOMContentLoaded`, such as an app shell that fills itself in,
//! gets a few seconds more before the read takes it. A page that may be a challenge waits on
//! the challenge check instead, which follows it until it clears.

use std::time::{Duration, Instant};

use super::{Shoot, Shot};
use crate::browser::context::BrowserContext;
use crate::browser::tab::Attached;
use crate::cdp::{Connection, Event};
use crate::failure::{Code, Result};

/// How long an unsettled page may take past the first read of it.
const SETTLE_FOR: Duration = Duration::from_secs(4);

/// How often a hollow page is read again.
const RECHECK: Duration = Duration::from_millis(250);

/// The fewest characters of text a page's body needs to count as filled in.
const HOLLOW: u64 = 200;

/// Whether the page's body holds almost no text yet.
pub(super) fn hollow(shot: &Shot) -> bool {
    shot.5 < HOLLOW
}

impl BrowserContext<'_> {
    /// Waits for the tab's load event, then reads the page again, and again every
    /// [`RECHECK`] while it stays hollow, for at most [`SETTLE_FOR`] and never past `ends`.
    /// Each pause reads the events that come, so iframes and workers still get attached.
    pub(super) fn settle(
        &self,
        connection: &mut Connection,
        tab: &Attached,
        (ends, state): (Instant, bool),
    ) -> Result<Shoot> {
        let until = (Instant::now() + SETTLE_FOR).min(ends);
        let left = || until.saturating_duration_since(Instant::now());
        let loaded = |event: &Event| {
            event.method == "Page.loadEventFired" && event.session.as_deref() == Some(&tab.session)
        };
        late_is_fine(connection.wait_for(loaded, left(), "load").map(drop))?;
        let mut shot = self.shoot(connection, tab, state)?;
        let never = |_: &Event| false;
        while hollow(&shot.0) && !left().is_zero() {
            let pause = connection.wait_for(never, RECHECK.min(left()), "text");
            late_is_fine(pause.map(drop))?;
            shot = self.shoot(connection, tab, state)?;
        }
        Ok(shot)
    }
}

fn late_is_fine(waited: Result<()>) -> Result<()> {
    match waited {
        Err(failure) if failure.code == Code::Timeout => Ok(()),
        waited => waited,
    }
}
