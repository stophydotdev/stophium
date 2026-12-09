//! What the recorder's thread does with each event Chromium sends it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::files::{self, CONSOLE, Captured, NETWORK, REQUEST, Reported};
use super::recorder::Shared;
use crate::cdp::{Connection, Event};
use crate::failure::{Code, Result};
use crate::tab;

const ATTACHED: &str = "Target.attachedToTarget";
/// How long a tab may take to turn a domain on. One held by a dialog is left unrecorded.
const ENABLE_WAIT: Duration = Duration::from_secs(1);
/// How long a read waits for an event before the thread checks whether it should stop.
const POLL: Duration = Duration::from_millis(1);

/// The recorder's connection, the tab behind each of its sessions, and the requests that have
/// not finished.
pub(super) struct Watcher {
    connection: Connection,
    shared: Arc<Shared>,
    folder: PathBuf,
    tabs: HashMap<String, String>,
    pending: HashMap<String, Pending>,
    /// When it started, in milliseconds since 1970. `Log.enable` repeats what the tab logged
    /// before, which no command of this recorder saw.
    since: f64,
}

/// A request that has not finished.
struct Pending {
    session: String,
    /// When it started on Chromium's monotonic clock, in seconds.
    started: f64,
    matched: bool,
    entry: Captured,
}

#[derive(Deserialize)]
struct Body {
    body: String,
    #[serde(rename = "base64Encoded")]
    base64: bool,
}

impl Watcher {
    /// Attaches to every tab now open, with `Network` and `Log` on, and to each that opens
    /// later. Chromium reports the open ones before it answers `Target.setAutoAttach`.
    pub(super) fn start(ws_url: &str, folder: PathBuf, shared: Arc<Shared>) -> Result<Self> {
        let mut connection = Connection::open(ws_url)?;
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |now| now.as_secs_f64() * 1000.0);
        let pages = json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true,
            "filter": [{"type": "page"}]});
        connection.call("Target.setAutoAttach", pages, None)?;
        let mut watcher = Self {
            connection,
            shared,
            folder,
            tabs: HashMap::new(),
            pending: HashMap::new(),
            since,
        };
        let attached = |event: &Event| event.method == ATTACHED;
        while let Ok(event) = watcher
            .connection
            .wait_for(attached, Duration::ZERO, "tabs")
        {
            watcher.enable(&event);
        }
        Ok(watcher)
    }

    /// Handles the next event: `Ok(false)` when none came in time, an error once the browser
    /// has gone.
    pub(super) fn step(&mut self) -> Result<bool> {
        match self.connection.wait_for(|_| true, POLL, "network") {
            Ok(event) => {
                self.handle(&event);
                Ok(true)
            }
            Err(failure) if failure.code == Code::Timeout => Ok(false),
            Err(failure) => Err(failure),
        }
    }

    fn handle(&mut self, event: &Event) {
        match event.method.as_str() {
            ATTACHED => self.enable(event),
            "Target.detachedFromTarget" => self.detached(event),
            "Network.requestWillBeSent" => self.sent(event),
            "Network.responseReceived" => self.responded(&event.params),
            "Network.loadingFinished" | "Network.loadingFailed" => self.ended(event),
            "Log.entryAdded" => self.logged(event),
            _ => {}
        }
    }

    fn enable(&mut self, event: &Event) {
        let (Some(session), Some(tab)) = (
            text(&event.params, "/sessionId"),
            text(&event.params, "/targetInfo/targetId"),
        ) else {
            return;
        };
        self.tabs
            .insert(session.to_owned(), tab::short(tab).to_owned());
        let network = self.turn_on(session, "Network.enable");
        network
            .and_then(|_| self.turn_on(session, "Log.enable"))
            .ok();
    }

    /// Calls `enable` in the tab, waiting at most [`ENABLE_WAIT`].
    fn turn_on(&mut self, session: &str, enable: &str) -> Result<Value> {
        let id = self.connection.send(enable, json!({}), Some(session))?;
        self.connection.reply(id, enable, ENABLE_WAIT)
    }

    /// Forgets the requests of a tab that closed, so commands no longer wait for them.
    fn detached(&mut self, event: &Event) {
        let Some(session) = text(&event.params, "/sessionId") else {
            return;
        };
        self.tabs.remove(session);
        let gone = self
            .pending
            .extract_if(|_, pending| pending.session == session);
        let matched = gone.filter(|(_, pending)| pending.matched).count();
        self.settled(matched);
    }

    fn sent(&mut self, event: &Event) {
        let params = &event.params;
        let (Some(id), Some(url), Some(session)) = (
            text(params, "/requestId"),
            text(params, "/request/url"),
            event.session.as_deref(),
        ) else {
            return;
        };
        if let Some(redirected) = self.pending.remove(id) {
            self.settled(usize::from(redirected.matched));
        }
        let matched = self.opened(url);
        let number = |pointer| params.pointer(pointer).and_then(Value::as_f64);
        let entry = Captured {
            time: number("/wallTime").unwrap_or_default(),
            tab: self.tabs.get(session).cloned().unwrap_or_default(),
            method: text(params, "/request/method")
                .unwrap_or_default()
                .to_owned(),
            url: url.to_owned(),
            kind: text(params, "/type").unwrap_or_default().to_owned(),
            request_headers: object(params, "/request/headers"),
            post_data: text(params, "/request/postData").map(str::to_owned),
            ..Captured::default()
        };
        let pending = Pending {
            session: session.to_owned(),
            started: number("/timestamp").unwrap_or_default(),
            matched,
            entry,
        };
        self.pending.insert(id.to_owned(), pending);
    }

    fn responded(&mut self, params: &Value) {
        let Some(pending) = text(params, "/requestId").and_then(|id| self.pending.get_mut(id))
        else {
            return;
        };
        let entry = &mut pending.entry;
        entry.status = params.pointer("/response/status").and_then(Value::as_i64);
        entry.mime = text(params, "/response/mimeType").map(str::to_owned);
        entry.response_headers = object(params, "/response/headers");
    }

    /// Writes a request that finished or failed: to the console file when it failed, and
    /// with its body to the network file when it matched. A request canceled before an error
    /// status came, as by a navigation, did not fail.
    fn ended(&mut self, event: &Event) {
        let params = &event.params;
        let Some((id, mut pending)) =
            text(params, "/requestId").and_then(|id| Some((id, self.pending.remove(id)?)))
        else {
            return;
        };
        let ended = params.pointer("/timestamp").and_then(Value::as_f64);
        let entry = &mut pending.entry;
        entry.ms = ended.map(|ended| (ended - pending.started) * 1000.0);
        entry.size = params.pointer("/encodedDataLength").and_then(Value::as_f64);
        entry.error = text(params, "/errorText").map(str::to_owned);
        let canceled = params.get("canceled") == Some(&Value::Bool(true));
        let failure = match (entry.status, &entry.error) {
            (Some(status), _) if status >= 400 => Some(status.to_string()),
            (_, Some(error)) if !canceled => Some(error.clone()),
            _ => None,
        };
        if let Some(failure) = failure {
            let failed = Reported {
                time: entry.time,
                tab: entry.tab.clone(),
                level: "error".to_owned(),
                source: REQUEST.to_owned(),
                text: format!("{} {failure}", entry.method),
                url: Some(entry.url.clone()),
            };
            files::append(&self.folder.join(CONSOLE), &failed).ok();
        }
        if !pending.matched {
            return;
        }
        if entry.status.is_some() {
            self.read_body(event.session.as_deref(), id, entry);
        }
        files::append(&self.folder.join(NETWORK), &pending.entry).ok();
        self.settled(1);
    }

    /// Keeps the response's body in `entry`, cut to [`files::BODY_BYTES`], when Chromium kept it.
    fn read_body(&mut self, session: Option<&str>, id: &str, entry: &mut Captured) {
        let asked = json!({"requestId": id});
        let body = self
            .connection
            .call_as::<Body>("Network.getResponseBody", asked, session);
        if let Ok(Body { body, base64 }) = body {
            let (kept, truncated) = files::cut(body);
            (entry.body, entry.base64, entry.truncated) = (Some(kept), base64, truncated);
        }
    }

    fn logged(&mut self, event: &Event) {
        let Some(entry) = event.params.get("entry") else {
            return;
        };
        let at = entry.get("timestamp").and_then(Value::as_f64);
        let Some(at) = at.filter(|at| *at >= self.since) else {
            return;
        };
        let session = event.session.as_deref().unwrap_or_default();
        let reported = Reported {
            time: at / 1000.0,
            tab: self.tabs.get(session).cloned().unwrap_or_default(),
            level: text(entry, "/level").unwrap_or_default().to_owned(),
            source: text(entry, "/source").unwrap_or_default().to_owned(),
            text: text(entry, "/text").unwrap_or_default().to_owned(),
            url: text(entry, "/url").map(str::to_owned),
        };
        files::append(&self.folder.join(CONSOLE), &reported).ok();
    }

    /// Whether `url` matches a pattern, counting the request as open when it does.
    fn opened(&self, url: &str) -> bool {
        let mut state = self.shared.lock();
        let matched = state.patterns.iter().any(|glob| super::matches(glob, url));
        if matched {
            state.open += 1;
            state.stirred = Some(Instant::now());
        }
        matched
    }

    /// Counts `matched` requests as written, or as gone.
    fn settled(&self, matched: usize) {
        if matched > 0 {
            let mut state = self.shared.lock();
            state.open = state.open.saturating_sub(matched);
            state.stirred = Some(Instant::now());
        }
    }
}

fn text<'v>(value: &'v Value, pointer: &str) -> Option<&'v str> {
    value.pointer(pointer).and_then(Value::as_str)
}

fn object(value: &Value, pointer: &str) -> Map<String, Value> {
    let found = value.pointer(pointer).and_then(Value::as_object);
    found.cloned().unwrap_or_default()
}
