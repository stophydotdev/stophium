//! What `set`, `network route` and `highlight` keep for the session's tabs. DevTools drops an
//! override once the session that set it detaches, and there is no daemon, so the session's
//! record keeps them, and each command runs beside a [`Watch`] that applies them to every tab,
//! and to every iframe running in a process of its own, before the command acts. The watch
//! also answers the requests that routes and credentials pause, so `Fetch` is on only while it
//! runs, and only when a route or credentials need it. Between commands the page sees none of
//! it, unless a long-lived `batch` or `mcp` keeps the watch.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::browser::tab::Attached;
use crate::cdp::{Connection, Event, text};
use crate::cli::commands::Context;
use crate::cli::network::route::{self, Route};
use crate::cli::watch::{self, Handler, RUN, Watch};
use crate::failure::{Code, Failure, Result};
use crate::state::storage::origin_of;

/// How long a tab may take to take each override. A tab held by a dialog takes no more.
const APPLY_WAIT: Duration = Duration::from_secs(1);

/// Calls on these domains go to the browser once, not to each tab.
const BROWSER: &str = "Browser.";

/// Overrides that headless Chromium keeps after the session that set them goes, and the call
/// that undoes each: a viewport would stay the emulated size in a window of another.
const UNDO: &[(&str, &str)] = &[(
    "Emulation.setDeviceMetricsOverride",
    "Emulation.clearDeviceMetricsOverride",
)];

/// What the session set for its tabs, kept in its record.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Overrides {
    /// The DevTools calls that set each override, by method: each tab takes them all.
    #[serde(default)]
    pub(crate) calls: BTreeMap<String, Value>,
    /// The rules of `network route`, oldest first.
    #[serde(default)]
    pub(crate) routes: Vec<Route>,
    #[serde(default)]
    pub(crate) credentials: Option<Credentials>,
    #[serde(default)]
    pub(crate) highlight: Option<Highlight>,
}

/// A login for the HTTP authentication prompts of one site.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Credentials {
    pub(crate) origin: String,
    pub(crate) user: String,
    pub(crate) password: String,
}

/// The element `highlight` outlines: its backend node id, and the target whose session reaches
/// it: its tab, or the iframe it is in when that runs in a process of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Highlight {
    pub(crate) target: String,
    pub(crate) node: u64,
}

impl Overrides {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The `Fetch.enable` call, when routes or credentials need requests paused. A login
    /// prompt pauses only requests that a pattern matched, so credentials pause every request.
    fn fetch(&self) -> Option<(String, Value)> {
        let patterns: Vec<Value> = if self.credentials.is_some() {
            vec![json!({"urlPattern": "*"})]
        } else {
            self.routes.iter().map(Route::pattern).collect()
        };
        let auth = self.credentials.is_some();
        let params = json!({"patterns": patterns, "handleAuthRequests": auth});
        (!patterns.is_empty()).then(|| ("Fetch.enable".to_owned(), params))
    }

    /// The calls each target takes as the watch attaches to it. Requests take extra headers and
    /// offline mode only from a session with `Network` on, and the overlay needs `DOM` on.
    fn calls_for(&self, target: &str) -> Vec<(String, Value)> {
        let iframes = json!({"autoAttach": true, "waitForDebuggerOnStart": true,
            "flatten": true, "filter": [{"type": "iframe"}]});
        let outline = json!({"showInfo": false, "borderColor": {"r": 255, "g": 0, "b": 0, "a": 1},
            "contentColor": {"r": 111, "g": 168, "b": 220, "a": 0.4}});
        let highlight = self.highlight.iter().filter(|shown| shown.target == target);
        let highlight = highlight.flat_map(|shown| {
            let node = json!({"backendNodeId": shown.node, "highlightConfig": outline});
            [
                ("DOM.enable", json!({})),
                ("Overlay.enable", json!({})),
                ("Overlay.highlightNode", node),
            ]
            .map(|(method, params)| (method.to_owned(), params))
        });
        let calls = self
            .calls
            .iter()
            .filter(|(method, _)| !method.starts_with(BROWSER));
        let network = self
            .calls
            .keys()
            .any(|method| method.starts_with("Network."));
        let network = network.then(|| ("Network.enable".to_owned(), json!({})));
        network
            .into_iter()
            .chain(calls.map(|(method, params)| (method.clone(), params.clone())))
            .chain(self.fetch())
            .chain(highlight)
            .chain([("Target.setAutoAttach".to_owned(), iframes)])
            .collect()
    }
}

/// A `name:value` header, as `set headers` and `network route --header` take them.
pub(crate) fn header(pair: &str) -> Result<(String, String)> {
    let split = pair
        .split_once(':')
        .filter(|(name, _)| !name.trim().is_empty());
    let (name, value) = split.ok_or_else(|| {
        Failure::new(
            Code::Usage,
            format!("`{pair}`: give a header as name:value"),
        )
    })?;
    Ok((name.trim().to_owned(), value.trim().to_owned()))
}

/// The origin of `url`, as credentials and a granted location are bound to one site.
pub(crate) fn site(url: &str) -> Result<String> {
    origin_of(url).ok_or_else(|| {
        let message = format!("`{url}` is no web site: open the site first, or give --origin");
        Failure::new(Code::Usage, message)
    })
}

/// The watch a long-lived `batch` or `mcp` keeps, with the overrides it applies.
pub(crate) type Kept = watch::Kept<Overrides>;

/// Runs `command` with the session's overrides applied to every tab, by a watch of its own or
/// the one a long-lived `batch` or `mcp` keeps, which starts again once they change. With none
/// set, it only reads the session's record.
pub(crate) fn applied<T>(context: &Context, command: impl FnOnce() -> Result<T>) -> Result<T> {
    let Ok(Some(record)) = context.store.load(&context.session) else {
        return command();
    };
    let (url, set) = (record.ws_url, record.carried.overrides);
    let start = || {
        let applying = Applying {
            overrides: set.clone(),
            sessions: Vec::new(),
            answered: HashSet::new(),
        };
        Watch::start(&url, Arc::new(set.clone()), applying)
    };
    let Some(held) = &context.held else {
        let watch = (!set.is_empty()).then(start).flatten();
        let outcome = command();
        watch.into_iter().for_each(Watch::end);
        return outcome;
    };
    let changed = held.overrides.with(|watch| *watch.shared() != set);
    if set.is_empty() || changed == Some(true) {
        held.overrides.stop();
    }
    if !set.is_empty() {
        held.overrides.on(&url, start, |_| ());
    }
    command()
}

/// The watch's side: the overrides it applies, the sessions it applied them in, and the
/// requests it gave the credentials to.
struct Applying {
    overrides: Overrides,
    sessions: Vec<String>,
    answered: HashSet<String>,
}

impl Handler for Applying {
    const HOLD: bool = true;

    /// Applies every override to the target, all sent at once and answered within
    /// [`APPLY_WAIT`], then lets it run if it is held at its start.
    fn attach(&mut self, connection: &mut Connection, tab: &Attached, _open: bool) {
        let session = Some(tab.session.as_str());
        self.sessions.push(tab.session.clone());
        let calls = self.overrides.calls_for(&tab.id);
        connection.pipeline_for(calls, session, APPLY_WAIT).ok();
        connection.send(RUN, json!({}), session).ok();
    }

    fn ready(&mut self, connection: &mut Connection) {
        let calls = self.overrides.calls.iter();
        for (method, params) in calls.filter(|(method, _)| method.starts_with(BROWSER)) {
            connection.call(method, params.clone(), None).ok();
        }
    }

    fn stop(&mut self, connection: &mut Connection) {
        let set = UNDO
            .iter()
            .filter(|(set, _)| self.overrides.calls.contains_key(*set));
        let undo: Vec<_> = set
            .map(|(_, undo)| ((*undo).to_owned(), json!({})))
            .collect();
        for (session, call) in self
            .sessions
            .iter()
            .flat_map(|session| undo.iter().map(move |call| (session, call)))
        {
            answers(connection, Some(session), call);
        }
    }

    fn event(&mut self, connection: &mut Connection, event: &Event) {
        let (method, params) = match event.method.as_str() {
            "Fetch.requestPaused" => route::answer(&self.overrides.routes, &event.params),
            "Fetch.authRequired" => ("Fetch.continueWithAuth", self.login(&event.params)),
            _ => return,
        };
        connection
            .send(method, params, event.session.as_deref())
            .ok();
    }
}

/// Makes `call` in the target and waits for its answer, which may be a failure, as for an
/// override an iframe does not take; false when the target does not answer in time.
fn answers(connection: &mut Connection, session: Option<&str>, call: &(String, Value)) -> bool {
    let (method, params) = call;
    let sent = connection.send(method, params.clone(), session);
    let reply = sent.and_then(|id| connection.reply(id, method, APPLY_WAIT));
    !reply.is_err_and(|failure| failure.code == Code::Timeout)
}

impl Applying {
    /// Gives the credentials to their own site's server, once per request: a second prompt
    /// means they were wrong. Other servers' prompts are cancelled, as a person cancels a
    /// prompt they have no login for, and proxies' are left to the relay.
    fn login(&mut self, params: &Value) -> Value {
        let id = text(params, "/requestId").unwrap_or_default().to_owned();
        let url = text(params, "/request/url").unwrap_or_default();
        let server = text(params, "/authChallenge/source") == Some("Server");
        let ours = self.overrides.credentials.as_ref();
        let ours = ours.filter(|login| server && origin_of(url).as_ref() == Some(&login.origin));
        let response = match ours {
            Some(login) if self.answered.insert(id.clone()) => json!({
                "response": "ProvideCredentials", "username": login.user, "password": login.password,
            }),
            _ if server => json!({"response": "CancelAuth"}),
            _ => json!({"response": "Default"}),
        };
        json!({"requestId": id, "authChallengeResponse": response})
    }
}
