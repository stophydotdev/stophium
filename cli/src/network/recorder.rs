//! The recorder behind [`super::recorded`]: a thread with its own DevTools connection, attached
//! to every tab while a command runs, or for as long as a long-lived `batch` or `mcp` keeps it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::watcher::Watcher;

/// How long a command waits for its recorder to attach to every tab.
const READY_WAIT: Duration = Duration::from_secs(10);
/// How long a command with `--capture` waits at most, after its own work, for the requests
/// it matched to finish.
const SETTLE_LIMIT: Duration = Duration::from_secs(2);
/// How long no matched request may start or finish before a command with `--capture` stops
/// waiting. A request an action starts reaches the recorder some milliseconds after it.
const QUIET: Duration = Duration::from_millis(250);
/// How often a command waiting for requests checks them.
const SETTLE_POLL: Duration = Duration::from_millis(10);
/// How long a stopping recorder goes on with what Chromium already sent.
const DRAIN: Duration = Duration::from_millis(100);

pub(super) struct Recorder {
    ws_url: String,
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
}

/// What the recorder's thread and the commands share.
#[derive(Default)]
pub(super) struct Shared {
    state: Mutex<State>,
    stop: AtomicBool,
}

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
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Recorder {
    /// A recorder attached to every tab of the browser at `ws_url`, writing to `folder`;
    /// `None` when it could not attach in time.
    pub(super) fn start(ws_url: String, folder: PathBuf, patterns: Vec<String>) -> Option<Self> {
        let state = Mutex::new(State {
            patterns,
            ..State::default()
        });
        let shared = Arc::new(Shared {
            state,
            ..Shared::default()
        });
        let (ready, attached) = mpsc::channel();
        let (url, recording) = (ws_url.clone(), Arc::clone(&shared));
        let worker = thread::spawn(move || record(&url, folder, &recording, &ready));
        if attached.recv_timeout(READY_WAIT) == Ok(true) {
            Some(Self {
                ws_url,
                shared,
                worker,
            })
        } else {
            shared.stop.store(true, Ordering::SeqCst);
            None
        }
    }

    fn watches(&self, ws_url: &str) -> bool {
        self.ws_url == ws_url && !self.worker.is_finished()
    }

    fn add(&self, patterns: Vec<String>) {
        let known = &mut self.shared.lock().patterns;
        known.extend(patterns);
        known.sort();
        known.dedup();
    }

    /// Waits until no matched request is open and none started or finished for [`QUIET`], or
    /// for [`SETTLE_LIMIT`] at most.
    pub(super) fn settle(&self) {
        let begun = Instant::now();
        while begun.elapsed() < SETTLE_LIMIT && !self.worker.is_finished() && !self.quiet(begun) {
            thread::sleep(SETTLE_POLL);
        }
    }

    fn quiet(&self, begun: Instant) -> bool {
        let still = |at: Instant| at.elapsed() >= QUIET;
        let state = self.shared.lock();
        state.open == 0 && still(begun) && state.stirred.is_none_or(still)
    }

    pub(super) fn stop(self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.worker.join().ok();
    }
}

/// The recorder a long-lived `batch` or `mcp` keeps from one command to the next.
#[derive(Default)]
pub(crate) struct Kept(RefCell<Option<Recorder>>);

impl Kept {
    /// Records the browser at `ws_url` from now on, matching `patterns` too: through the
    /// recorder an earlier command started, or a new one for a new browser.
    pub(super) fn begin(&self, ws_url: String, folder: PathBuf, patterns: Vec<String>) {
        let mut kept = self.0.borrow_mut();
        if let Some(stale) = kept.take_if(|recorder| !recorder.watches(&ws_url)) {
            stale.stop();
        }
        match kept.as_ref() {
            Some(recorder) => recorder.add(patterns),
            None => *kept = Recorder::start(ws_url, folder, patterns),
        }
    }

    pub(super) fn settle(&self) {
        if let Some(recorder) = self.0.borrow().as_ref() {
            recorder.settle();
        }
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Some(recorder) = self.0.get_mut().take() {
            recorder.stop();
        }
    }
}

/// Attaches to every tab, says on `ready` whether it could, then records until told to stop
/// or the browser goes away. Once told, it goes on with what Chromium already sent.
fn record(ws_url: &str, folder: PathBuf, shared: &Arc<Shared>, ready: &Sender<bool>) {
    let Ok(mut watcher) = Watcher::start(ws_url, folder, Arc::clone(shared)) else {
        ready.send(false).ok();
        return;
    };
    ready.send(true).ok();
    let mut stopping: Option<Instant> = None;
    loop {
        if stopping.is_none() && shared.stop.load(Ordering::SeqCst) {
            stopping = Some(Instant::now());
        }
        let Ok(handled) = watcher.step() else {
            return;
        };
        if stopping.is_some_and(|since| !handled || since.elapsed() > DRAIN) {
            return;
        }
    }
}
