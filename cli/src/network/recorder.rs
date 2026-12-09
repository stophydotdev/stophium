//! The recorder behind [`super::recorded`]: a [`Watch`] that turns on `Network` and `Log` in
//! every tab and writes what they report, while a command runs, or for as long as a long-lived
//! `batch` or `mcp` keeps it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::watcher::Recording;
use crate::poll;
use crate::watch::{self, Watch};

/// How long a command with `--capture` waits at most, after its own work, for the requests
/// it matched to finish.
const SETTLE_LIMIT: Duration = Duration::from_secs(2);
/// How long no matched request may start or finish before a command with `--capture` stops
/// waiting. A request an action starts reaches the recorder some milliseconds after it.
const QUIET: Duration = Duration::from_millis(250);
/// How often a command waiting for requests checks them.
const SETTLE_POLL: Duration = Duration::from_millis(10);

/// A running recorder.
pub(super) type Recorder = Watch<Shared>;

/// The recorder a long-lived `batch` or `mcp` keeps.
pub(crate) type Kept = watch::Kept<Shared>;

/// A recorder on every tab of the browser at `ws_url`, writing to `folder`; `None` when it
/// could not attach in time.
pub(super) fn start(ws_url: &str, folder: PathBuf, patterns: Vec<String>) -> Option<Recorder> {
    let shared = Arc::new(Shared(Mutex::new(State {
        patterns,
        ..State::default()
    })));
    let recording = Recording::new(folder, Arc::clone(&shared));
    Watch::start(ws_url, shared, recording)
}

/// What the recorder and the commands share.
pub(crate) struct Shared(Mutex<State>);

#[derive(Default)]
pub(super) struct State {
    /// The `--capture` patterns: a request whose address matches one is written with its body.
    pub(super) patterns: Vec<String>,
    /// How many matched requests are not written yet.
    pub(super) open: usize,
    /// When a matched request last started or was written.
    pub(super) stirred: Option<Instant>,
}

impl Shared {
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Matches `patterns` too from now on.
    pub(super) fn add(&self, patterns: Vec<String>) {
        let known = &mut self.lock().patterns;
        known.extend(patterns);
        known.sort();
        known.dedup();
    }

    fn quiet(&self, begun: Instant) -> bool {
        let still = |at: Instant| at.elapsed() >= QUIET;
        let state = self.lock();
        state.open == 0 && still(begun) && state.stirred.is_none_or(still)
    }
}

/// Waits until no matched request is open and none started or finished for [`QUIET`], or
/// for [`SETTLE_LIMIT`] at most.
pub(super) fn settle(recorder: &Recorder) {
    let begun = Instant::now();
    let done = || (!recorder.running() || recorder.shared().quiet(begun)).then_some(());
    poll::until(SETTLE_LIMIT, SETTLE_POLL, done);
}
