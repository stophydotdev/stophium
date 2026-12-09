//! The guard behind [`super::guarded`]: a [`Watch`] that turns on dialog events in every tab
//! and answers each dialog, while a command runs, or for as long as a long-lived `batch` or
//! `mcp` keeps it.
//!
//! Chromium reports a dialog only to sessions that had page events on when it opened, and a
//! later session's calls to that page hang. A tab with a dialog no session saw stays stuck,
//! except that Chrome dismisses a tab's dialog when the tab is hidden while no DevTools session
//! is attached to it. Chromium holds a new tab at its start until the guard lets it run, so the
//! guard sees a popup's first dialog. A tab held at its start for the guard stays held after
//! the guard's session goes, until some session lets it run.

mod answer;

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::json;

use super::{Answered, Found};
use crate::carried::Answer;
use crate::cdp::{Connection, Event};
use crate::failure::{Code, Result};
use crate::watch::{self, Handler, RUN, Tab, Watch};

/// How long a command waits for its guard to finish answering a dialog.
const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// How long an open tab may take to answer the guard. One that takes longer is taken to be
/// held by a dialog that opened while no command ran.
const PROBE: Duration = Duration::from_secs(1);

const OPENED: &str = "Page.javascriptDialogOpening";

/// A running guard.
pub(super) type Guard = Watch<Shared>;

/// The guard a long-lived `batch` or `mcp` keeps.
pub(crate) type Kept = watch::Kept<Shared>;

/// A guard on every tab of the browser at `ws_url`, answering the next confirm or prompt with
/// `plan`; `None` when it could not attach in time.
pub(super) fn start(ws_url: &str, plan: Option<Answer>) -> Option<Guard> {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            plan,
            ..State::default()
        }),
        settled: Condvar::new(),
    });
    let dialogs = Dialogs {
        shared: Arc::clone(&shared),
        tabs: HashMap::new(),
        stuck: Vec::new(),
    };
    Watch::start(ws_url, shared, dialogs)
}

/// What the guard and the commands share.
pub(crate) struct Shared {
    state: Mutex<State>,
    /// Signalled each time the guard finishes answering a dialog.
    settled: Condvar,
}

#[derive(Default)]
struct State {
    plan: Option<Answer>,
    answered: Vec<Answered>,
    /// Whether the guard is answering a dialog now.
    answering: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The dialogs answered since the last call, once one being answered now is done; from now
    /// on the next confirm or prompt takes `plan`.
    pub(super) fn swap(&self, plan: Option<Answer>) -> Vec<Answered> {
        let answering = |state: &mut State| state.answering;
        let waited = self
            .settled
            .wait_timeout_while(self.lock(), ANSWER_WAIT, answering);
        let mut state = waited.unwrap_or_else(PoisonError::into_inner).0;
        state.plan = plan;
        std::mem::take(&mut state.answered)
    }
}

/// The guard's side of the watch: the tab behind each of its sessions, and the open tabs a
/// dialog no session saw is holding.
struct Dialogs {
    shared: Arc<Shared>,
    tabs: HashMap<String, String>,
    stuck: Vec<String>,
}

impl Handler for Dialogs {
    const HOLD: bool = true;

    /// Arms the tab. An open tab that does not answer in time either crashed, or is held by a
    /// dialog no session saw: the guard detaches from it, and dismisses that dialog once every
    /// open tab is armed.
    fn attach(&mut self, connection: &mut Connection, tab: &Tab, open: bool) {
        let Ok(enable) = self.arm(connection, tab) else {
            return;
        };
        if !open {
            return;
        }
        let reply = connection.reply(enable, "Page.enable", PROBE);
        if !reply.is_err_and(|failure| failure.code == Code::Timeout) {
            return;
        }
        let crashed = crashed(connection, tab);
        if self.detach(connection, tab).is_err() {
            return;
        }
        if crashed {
            let tab = tab.id.clone();
            let found = Found::Crashed;
            self.shared.lock().answered.push(Answered { tab, found });
        } else {
            self.stuck.push(tab.id.clone());
        }
    }

    fn ready(&mut self, connection: &mut Connection) {
        for id in std::mem::take(&mut self.stuck) {
            self.unstick(connection, &id).ok();
        }
    }

    fn event(&mut self, connection: &mut Connection, event: &Event) {
        if event.method == OPENED {
            self.answer(connection, event);
        }
    }
}

/// Whether the tab's renderer is gone. The browser answers `Inspector.enable` itself, and
/// reports a crashed tab before it answers.
fn crashed(connection: &mut Connection, tab: &Tab) -> bool {
    let session = Some(tab.session.as_str());
    let crash = |event: &Event| {
        event.method == "Inspector.targetCrashed" && event.session.as_deref() == session
    };
    let enabled = connection
        .send("Inspector.enable", json!({}), session)
        .and_then(|id| connection.reply(id, "Inspector.enable", PROBE));
    enabled.is_ok()
        && connection
            .wait_for(crash, Duration::ZERO, "a crash")
            .is_ok()
}

impl Dialogs {
    /// Turns on dialog events in the tab, then lets it run if it is held at its start: a new
    /// tab, or one a guard that was killed left held. Chromium handles both in order, so the
    /// tab cannot open a dialog the guard misses. Returns the number of the `Page.enable` call.
    fn arm(&mut self, connection: &mut Connection, tab: &Tab) -> Result<u64> {
        let session = Some(tab.session.as_str());
        let enable = connection.send("Page.enable", json!({}), session)?;
        connection.send(RUN, json!({}), session)?;
        self.tabs.insert(tab.session.clone(), tab.id.clone());
        Ok(enable)
    }

    fn detach(&mut self, connection: &mut Connection, tab: &Tab) -> Result<()> {
        self.tabs.remove(&tab.session);
        let detach = json!({"sessionId": tab.session});
        connection.call("Target.detachFromTarget", detach, None)?;
        Ok(())
    }

    /// Dismisses the dialog holding a stuck tab by minimizing and restoring its window, then
    /// arms it again. Every stuck tab is detached first, as a popup and its opener share a
    /// renderer and either may hold the dialog.
    fn unstick(&mut self, connection: &mut Connection, id: &str) -> Result<()> {
        let window =
            connection.call("Browser.getWindowForTarget", json!({"targetId": id}), None)?;
        let restored = window.pointer("/bounds/windowState").cloned();
        let restored = restored.unwrap_or_else(|| json!("normal"));
        for state in [json!("minimized"), restored] {
            let bounds =
                json!({"windowId": window.get("windowId"), "bounds": {"windowState": state}});
            connection.call("Browser.setWindowBounds", bounds, None)?;
        }
        let session = watch::attach(connection, id)?;
        let tab = Tab {
            session,
            id: id.to_owned(),
        };
        self.arm(connection, &tab)?;
        self.shared.lock().answered.push(Answered {
            tab: tab.id,
            found: Found::Held,
        });
        Ok(())
    }
}
