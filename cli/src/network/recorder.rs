//! The recorder behind [`super::recorded`]: a [`Watch`] that turns on `Network` and `Log` in
//! every tab and writes what they report, while a command runs, or for as long as a long-lived
//! `batch` or `mcp` keeps it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{CONSOLE, NETWORK, REQUEST, append};
use crate::cdp::{Connection, Event, text};
use crate::tab;
use crate::watch::{self, Handler, Opened, Watch};

mod entries;
mod rider;

#[cfg(test)]
pub(super) use entries::cut;
pub(crate) use rider::Riding;

use crate::{poll, wait};

/// How long a command with `--capture` waits at most, after its own work, for the requests
/// it matched to finish.
const SETTLE_LIMIT: Duration = Duration::from_secs(2);
/// How long no matched request may start or finish before a command with `--capture` stops
/// waiting. A request an action starts reaches the recorder some milliseconds after it.
const QUIET: Duration = Duration::from_millis(250);
/// How long a tab may take to turn a domain on. One held by a dialog is left unrecorded.
const ENABLE_WAIT: Duration = Duration::from_secs(1);
/// The most of a body kept: longer ones are cut there, on a character boundary, and marked
/// `truncated`. Base64 text is plain ASCII and the limit a multiple of four, so a cut one
/// still decodes.
const BODY_BYTES: usize = 5 << 20;

/// The recorder a long-lived `batch` or `mcp` keeps.
pub(crate) type Kept = watch::Kept<Mutex<Shared>>;

type Recorder = Watch<Mutex<Shared>>;

/// What the recorder and the commands share.
#[derive(Default)]
pub(crate) struct Shared {
    /// The `--capture` patterns: a request whose address matches one is written with its body.
    patterns: Vec<String>,
    /// How many matched requests are not written yet.
    open: usize,
    /// When a matched request last started or was written.
    stirred: Option<Instant>,
}

/// The recorder's side of the watch.
#[derive(Default)]
pub(crate) struct Recording {
    shared: Arc<Mutex<Shared>>,
    folder: PathBuf,
    /// When it started, in milliseconds since 1970. `Log.enable` repeats what a tab logged
    /// before, which no command of this recorder saw, so entries from before then are dropped.
    since: f64,
    /// The short id of the tab behind each of its sessions.
    tabs: HashMap<String, String>,
    /// The requests that have not finished, by id.
    pending: HashMap<String, Pending>,
    /// Requests that matched and finished, by the number of the call for the body a rider sent.
    bodies: HashMap<u64, Finished>,
}

/// A request that matched and finished: its id, its tab's short id, what Chromium said as it
/// ended, and the rest.
struct Finished {
    id: String,
    tab: String,
    params: Value,
    request: Pending,
}

/// A request that has not finished: its tab's session, whether it matched a pattern, what
/// Chromium said as it was sent, and the response once it came.
struct Pending {
    session: String,
    matched: bool,
    sent: Value,
    response: Value,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A recorder on every tab of the browser at `ws_url`, writing to `folder`; `None` when it
/// could not attach in time.
pub(super) fn start(ws_url: &str, folder: PathBuf) -> Option<Recorder> {
    let recording = Recording::new(folder, Arc::default());
    Watch::start(ws_url, Arc::clone(&recording.shared), recording)
}

/// Matches `patterns` too from now on.
pub(crate) fn add(shared: &Mutex<Shared>, patterns: &[String]) {
    let known = &mut lock(shared).patterns;
    known.extend_from_slice(patterns);
    known.sort();
    known.dedup();
}

/// Waits until no matched request is open and none started or finished for [`QUIET`], or
/// for [`SETTLE_LIMIT`] at most, while the recorder still `runs`.
pub(crate) fn settle(shared: &Mutex<Shared>, runs: impl Fn() -> bool) {
    let begun = Instant::now();
    poll::until(SETTLE_LIMIT, Duration::from_millis(10), || {
        (quiet(shared, begun) || !runs()).then_some(())
    });
}

/// Whether no matched request is open, and none started or finished for [`QUIET`], nor since
/// `begun`.
fn quiet(shared: &Mutex<Shared>, begun: Instant) -> bool {
    let still = |at: Instant| at.elapsed() >= QUIET;
    let shared = lock(shared);
    shared.open == 0 && still(begun) && shared.stirred.is_none_or(still)
}

impl Handler for Recording {
    /// A stopping recorder goes on with what Chromium already sent, for this long at most.
    const DRAIN: Duration = Duration::from_millis(100);

    /// Turns on `Network`, then `Log`, in the tab, waiting at most [`ENABLE_WAIT`] for both.
    fn attach(&mut self, connection: &mut Connection, opened: &Opened) {
        let tab = &opened.tab;
        let short = tab::short(&tab.id).to_owned();
        self.tabs.insert(tab.session.clone(), short);
        let enables = vec![("Network.enable", json!({})), ("Log.enable", json!({}))];
        let session = Some(tab.session.as_str());
        connection.pipeline_for(enables, session, ENABLE_WAIT).ok();
    }

    fn event(&mut self, connection: &mut Connection, event: &Event) {
        let params = &event.params;
        let session = event.session.clone().unwrap_or_default();
        let id = text(params, "/requestId").unwrap_or_default();
        match event.method.as_str() {
            "Target.detachedFromTarget" => self.detached(text(params, "/sessionId")),
            "Network.requestWillBeSent" => self.sent(id, session, params),
            "Network.responseReceived" => self.responded(id, params),
            "Network.loadingFinished" | "Network.loadingFailed" => self.end(connection, id, params),
            "Log.entryAdded" => self.logged(&session, params),
            _ => {}
        }
    }
}

impl Recording {
    /// Writes a request that finished or failed, with its body when it matched.
    fn end(&mut self, connection: &mut Connection, id: &str, params: &Value) {
        if let Some(finished) = self.ended(id, params) {
            self.write(connection, finished);
        }
    }

    /// A recorder that writes to `folder` what happens from now on, sharing `shared` with the
    /// commands.
    pub(crate) fn new(folder: PathBuf, shared: Arc<Mutex<Shared>>) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let since = now.unwrap_or_default().as_secs_f64() * 1e3;
        Self {
            shared,
            folder,
            since,
            ..Self::default()
        }
    }

    /// Forgets the requests of a tab that closed, so commands no longer wait for them.
    fn detached(&mut self, session: Option<&str>) {
        let session = session.unwrap_or_default();
        self.tabs.remove(session);
        let pending = &mut self.pending;
        let gone = pending.extract_if(|_, request| request.session == session);
        let matched = gone.filter(|(_, request)| request.matched).count();
        self.count(0, matched);
    }

    /// Keeps a request until it ends; one sent again under the same id was redirected.
    fn sent(&mut self, id: &str, session: String, params: &Value) {
        let redirected = self.pending.remove(id).is_some_and(|old| old.matched);
        let url = text(params, "/request/url").unwrap_or_default();
        let matched = lock(&self.shared)
            .patterns
            .iter()
            .any(|p| wait::glob(p, url, true));
        self.count(usize::from(matched), usize::from(redirected));
        let (sent, response) = (params.clone(), Value::Null);
        let pending = Pending {
            session,
            matched,
            sent,
            response,
        };
        self.pending.insert(id.to_owned(), pending);
    }

    fn responded(&mut self, id: &str, params: &Value) {
        if let Some(pending) = self.pending.get_mut(id) {
            pending.response = params.get("response").cloned().unwrap_or_default();
        }
    }

    /// Counts `opened` more matched requests as open, and `closed` as written or gone.
    fn count(&self, opened: usize, closed: usize) {
        if opened + closed > 0 {
            let mut shared = lock(&self.shared);
            shared.open = (shared.open + opened).saturating_sub(closed);
            shared.stirred = Some(Instant::now());
        }
    }
}
