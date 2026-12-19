use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{CONSOLE, NETWORK, REQUEST, append};
use crate::browser::tab::{self, Attached};
use crate::cdp::{Connection, Event, text};
use crate::cli::watch::{self, Handler, Watch};

mod entries;
mod rider;

#[cfg(test)]
pub(super) use entries::cut;
pub(crate) use rider::Riding;

use crate::{cli::wait, poll};

const SETTLE_LIMIT: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(250);
const ENABLE_WAIT: Duration = Duration::from_secs(1);
/// Base64 text is plain ASCII and the limit a multiple of four, so a cut one still decodes.
const BODY_BYTES: usize = 5 << 20;

pub(crate) type Kept = watch::Kept<Mutex<Shared>>;

type Recorder = Watch<Mutex<Shared>>;

#[derive(Default)]
pub(crate) struct Shared {
    patterns: Vec<String>,
    open: usize,
    stirred: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct Recording {
    shared: Arc<Mutex<Shared>>,
    folder: PathBuf,
    /// `Log.enable` repeats what a tab logged before, which no command of this recorder saw, so
    /// entries from before then are dropped.
    since: f64,
    tabs: HashMap<String, String>,
    pending: HashMap<String, Pending>,
    bodies: HashMap<u64, Finished>,
}

struct Finished {
    id: String,
    tab: String,
    params: Value,
    request: Pending,
}

struct Pending {
    session: String,
    matched: bool,
    sent: Value,
    response: Value,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn start(ws_url: &str, folder: PathBuf) -> Option<Recorder> {
    let recording = Recording::new(folder);
    Watch::start(ws_url, Arc::clone(&recording.shared), recording)
}

pub(super) fn add(recorder: &Recorder, patterns: &[String]) {
    let known = &mut lock(recorder.shared()).patterns;
    known.extend_from_slice(patterns);
    known.sort();
    known.dedup();
}

pub(super) fn settle(recorder: &Recorder) {
    let begun = Instant::now();
    poll::until(SETTLE_LIMIT, Duration::from_millis(10), || {
        (quiet(recorder.shared(), begun) || !recorder.running()).then_some(())
    });
}

fn quiet(shared: &Mutex<Shared>, begun: Instant) -> bool {
    let still = |at: Instant| at.elapsed() >= QUIET;
    let shared = lock(shared);
    shared.open == 0 && still(begun) && shared.stirred.is_none_or(still)
}

impl Handler for Recording {
    const DRAIN: Duration = Duration::from_millis(100);

    fn attach(&mut self, connection: &mut Connection, tab: &Attached, _open: bool) {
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
    fn end(&mut self, connection: &mut Connection, id: &str, params: &Value) {
        if let Some(finished) = self.ended(id, params) {
            self.write(connection, finished);
        }
    }

    fn new(folder: PathBuf) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let since = now.unwrap_or_default().as_secs_f64() * 1e3;
        Self {
            folder,
            since,
            ..Self::default()
        }
    }

    fn detached(&mut self, session: Option<&str>) {
        let session = session.unwrap_or_default();
        self.tabs.remove(session);
        let pending = &mut self.pending;
        let gone = pending.extract_if(|_, request| request.session == session);
        let matched = gone.filter(|(_, request)| request.matched).count();
        self.count(0, matched);
    }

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

    fn count(&self, opened: usize, closed: usize) {
        if opened + closed > 0 {
            let mut shared = lock(&self.shared);
            shared.open = (shared.open + opened).saturating_sub(closed);
            shared.stirred = Some(Instant::now());
        }
    }
}
