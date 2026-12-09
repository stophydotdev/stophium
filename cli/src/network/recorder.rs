//! The recorder behind [`super::recorded`]: a [`Watch`] that turns on `Network` and `Log` in
//! every tab and writes what they report, while a command runs, or for as long as a long-lived
//! `batch` or `mcp` keeps it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{CONSOLE, NETWORK, REQUEST, append, matches};
use crate::cdp::{Connection, Event};
use crate::poll;
use crate::tab;
use crate::watch::{self, Handler, Tab, Watch};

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
struct Recording {
    shared: Arc<Mutex<Shared>>,
    folder: PathBuf,
    /// When it started, in milliseconds since 1970. `Log.enable` repeats what a tab logged
    /// before, which no command of this recorder saw, so entries from before then are dropped.
    since: f64,
    /// The short id of the tab behind each of its sessions.
    tabs: HashMap<String, String>,
    /// The requests that have not finished, by id.
    pending: HashMap<String, Pending>,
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
    let mut recording = Recording::default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    (recording.folder, recording.since) = (folder, now.unwrap_or_default().as_secs_f64() * 1e3);
    Watch::start(ws_url, Arc::clone(&recording.shared), recording)
}

/// Matches `patterns` too from now on.
pub(super) fn add(recorder: &Recorder, patterns: &[String]) {
    let known = &mut lock(recorder.shared()).patterns;
    known.extend_from_slice(patterns);
    known.sort();
    known.dedup();
}

/// Waits until no matched request is open and none started or finished for [`QUIET`], or
/// for [`SETTLE_LIMIT`] at most.
pub(super) fn settle(recorder: &Recorder) {
    let begun = Instant::now();
    let still = |at: Instant| at.elapsed() >= QUIET;
    poll::until(SETTLE_LIMIT, Duration::from_millis(10), || {
        let shared = lock(recorder.shared());
        let quiet = shared.open == 0 && still(begun) && shared.stirred.is_none_or(still);
        (quiet || !recorder.running()).then_some(())
    });
}

impl Handler for Recording {
    /// A stopping recorder goes on with what Chromium already sent, for this long at most.
    const DRAIN: Duration = Duration::from_millis(100);

    /// Turns on `Network`, then `Log`, in the tab, waiting at most [`ENABLE_WAIT`] for each.
    fn attach(&mut self, connection: &mut Connection, tab: &Tab, _open: bool) {
        let short = tab::short(&tab.id).to_owned();
        self.tabs.insert(tab.session.clone(), short);
        let enabled = ["Network.enable", "Log.enable"]
            .into_iter()
            .try_for_each(|enable| {
                let id = connection.send(enable, json!({}), Some(&tab.session))?;
                connection.reply(id, enable, ENABLE_WAIT).map(drop)
            });
        enabled.ok();
    }

    fn event(&mut self, connection: &mut Connection, event: &Event) {
        let params = &event.params;
        let session = event.session.clone().unwrap_or_default();
        let id = text(params, "/requestId").unwrap_or_default();
        match event.method.as_str() {
            "Target.detachedFromTarget" => self.detached(text(params, "/sessionId")),
            "Network.requestWillBeSent" => self.sent(id, session, params),
            "Network.responseReceived" => self.responded(id, params),
            "Network.loadingFinished" | "Network.loadingFailed" => {
                self.ended(connection, id, params);
            }
            "Log.entryAdded" => self.logged(&session, params),
            _ => {}
        }
    }
}

impl Recording {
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
        let matched = lock(&self.shared).patterns.iter().any(|p| matches(p, url));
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

    /// Writes a request that finished or failed: to the console file when it failed, and
    /// with its body to the network file when it matched. A request canceled before an error
    /// status came, as by a navigation, did not fail.
    fn ended(&mut self, connection: &mut Connection, id: &str, params: &Value) {
        let Some(request) = self.pending.remove(id) else {
            return;
        };
        let (session, sent, response) = (request.session, request.sent, request.response);
        let number = |value: &Value, key| value.get(key).and_then(Value::as_f64);
        let status = response.get("status").and_then(Value::as_i64);
        let error = text(params, "/errorText");
        let method = text(&sent, "/request/method").unwrap_or_default();
        let url = text(&sent, "/request/url").unwrap_or_default();
        let time = number(&sent, "wallTime").unwrap_or_default();
        let tab = self.tabs.get(&session).cloned().unwrap_or_default();
        let canceled = params.get("canceled") == Some(&Value::Bool(true));
        let failure = match (status, error) {
            (Some(status), _) if status >= 400 => Some(status.to_string()),
            (_, Some(error)) if !canceled => Some(error.to_owned()),
            _ => None,
        };
        if let Some(failure) = failure {
            let text = format!("{method} {failure}");
            let failed = json!({"time": time, "tab": tab, "level": "error", "source": REQUEST,
                "text": text, "url": url});
            append(&self.folder.join(CONSOLE), &failed).ok();
        }
        if !request.matched {
            return;
        }
        let asked = json!({"requestId": id});
        let reply = match status {
            Some(_) => connection.call("Network.getResponseBody", asked, Some(&session)),
            None => Ok(Value::Null),
        };
        let reply = reply.unwrap_or_default();
        let body = text(&reply, "/body").map(cut);
        let base64 = body.is_some() && reply.get("base64Encoded") == Some(&Value::Bool(true));
        let ms = number(params, "timestamp").zip(number(&sent, "timestamp"));
        let entry = json!({
            "time": time, "tab": tab, "method": method, "url": url, "status": status,
            "type": text(&sent, "/type").unwrap_or_default(),
            "mime": text(&response, "/mimeType"),
            "size": number(params, "encodedDataLength"),
            "ms": ms.map(|(ended, started)| (ended - started) * 1000.0),
            "request_headers": object(&sent, "/request/headers"),
            "response_headers": object(&response, "/headers"),
            "base64": base64, "truncated": body.is_some_and(|(_, truncated)| truncated),
        });
        let (posted, body) = (text(&sent, "/request/postData"), body.map(|(body, _)| body));
        let optional = [("post_data", posted), ("error", error), ("body", body)];
        append(&self.folder.join(NETWORK), &with(entry, optional)).ok();
        self.count(0, 1);
    }

    fn logged(&self, session: &str, params: &Value) {
        let entry = params.get("entry").unwrap_or(&Value::Null);
        let at = entry.get("timestamp").and_then(Value::as_f64);
        let Some(at) = at.filter(|at| *at >= self.since) else {
            return;
        };
        let tab = self.tabs.get(session).cloned().unwrap_or_default();
        let field = |key| entry.get(key).cloned().unwrap_or_default();
        let reported = json!({"time": at / 1000.0, "tab": tab, "level": field("level"),
            "source": field("source"), "text": field("text")});
        let reported = with(reported, [("url", text(entry, "/url"))]);
        append(&self.folder.join(CONSOLE), &reported).ok();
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

/// `body` cut to at most [`BODY_BYTES`], and whether it was cut.
pub(super) fn cut(body: &str) -> (&str, bool) {
    let kept = body.floor_char_boundary(BODY_BYTES);
    (body.get(..kept).unwrap_or_default(), kept < body.len())
}

/// `entry` with each field of `optional` that is there.
fn with<const N: usize>(mut entry: Value, optional: [(&str, Option<&str>); N]) -> Value {
    let present = optional
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?.into())));
    if let Value::Object(fields) = &mut entry {
        fields.extend(present);
    }
    entry
}

fn text<'v>(value: &'v Value, pointer: &str) -> Option<&'v str> {
    value.pointer(pointer).and_then(Value::as_str)
}

fn object(value: &Value, pointer: &str) -> Value {
    let found = value.pointer(pointer).filter(|found| found.is_object());
    found.cloned().unwrap_or_else(|| json!({}))
}
