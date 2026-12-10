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

mod inline;

pub(crate) use inline::{Rider, guarding, pump, ride, running};
pub(super) use inline::{finish, wait};

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use super::Found;
use crate::carried::Answer as Planned;
use crate::cdp::{Connection, Event, Outbox, text};
use crate::failure::{Code, Result};
use crate::tab::Attached;
use crate::watch::{self, Handler, RUN, Watch};

/// How long a command waits for its guard to finish answering a dialog.
const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// How long an open tab may take to answer the guard. One that takes longer, and is not loading
/// a new document, is taken to be held by a dialog that opened while no command ran.
const PROBE: Duration = Duration::from_secs(1);

/// The guard a long-lived `batch` or `mcp` keeps.
pub(crate) type Kept = watch::Kept<Shared>;

/// A guard on every tab of the browser at `ws_url`, answering the next confirms and prompts
/// with `plan`; `None` when it could not attach in time.
pub(super) fn start(ws_url: &str, plan: Vec<Planned>) -> Option<Watch<Shared>> {
    let dialogs = Dialogs::new(plan);
    Watch::start(ws_url, Arc::clone(&dialogs.shared), dialogs)
}

/// What the guard and the commands share.
#[derive(Default)]
pub(crate) struct Shared {
    state: Mutex<State>,
    /// Signalled each time the guard finishes answering a dialog.
    settled: Condvar,
}

#[derive(Default)]
struct State {
    /// The answers planned for the confirms and prompts of the command running now, in order.
    plan: Vec<Planned>,
    /// How many confirms and prompts took one of them.
    taken: usize,
    found: Vec<Found>,
    /// Whether the guard is answering a dialog now.
    answering: bool,
}

impl State {
    /// The planned answer the next confirm or prompt takes: the next in order, or the last
    /// again once each was taken.
    fn take(&mut self) -> Option<Planned> {
        let next = self.plan.get(self.taken).or(self.plan.last()).cloned();
        self.taken += usize::from(next.is_some());
        next
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the guard found since the last call, once a dialog it is answering now is done;
    /// from now on the confirms and prompts take `plan`.
    pub(super) fn swap(&self, plan: Vec<Planned>) -> Vec<Found> {
        let answering = |state: &mut State| state.answering;
        let waited = self
            .settled
            .wait_timeout_while(self.lock(), ANSWER_WAIT, answering);
        let mut state = waited.unwrap_or_else(PoisonError::into_inner).0;
        (state.plan, state.taken) = (plan, 0);
        std::mem::take(&mut state.found)
    }
}

/// The guard's side of the watch: the tab behind each of its sessions, the open tabs a
/// dialog no session saw is holding, and the answers it sent without waiting, each as the
/// dialog it lists once Chromium takes it.
#[derive(Default)]
pub(super) struct Dialogs {
    pub(super) shared: Arc<Shared>,
    tabs: HashMap<String, String>,
    stuck: Vec<String>,
    answering: HashMap<u64, Found>,
}

impl Handler for Dialogs {
    const HOLD: bool = true;

    /// Arms the tab, and probes it when it was open as the guard started.
    fn attach(&mut self, connection: &mut Connection, tab: &Attached, open: bool) {
        if let Ok(enable) = self.arm(connection, tab)
            && open
        {
            let reply = connection.reply(enable, "Page.enable", PROBE);
            self.probe(connection, tab, reply.map(drop));
        }
    }

    fn ready(&mut self, connection: &mut Connection) {
        for id in std::mem::take(&mut self.stuck) {
            self.unstick(connection, &id).ok();
        }
    }

    fn event(&mut self, connection: &mut Connection, event: &Event) {
        if event.method == "Page.javascriptDialogOpening" {
            self.answer(connection, event);
        }
    }
}

impl Dialogs {
    /// Judges an open tab by how it answered `Page.enable`. One that did not answer in time
    /// is loading a new document, crashed, or is held by a dialog no session saw: the guard
    /// leaves a loading tab armed, detaches from the others, and dismisses the dialog once
    /// every open tab is armed.
    fn probe(&mut self, connection: &mut Connection, tab: &Attached, reply: Result<()>) {
        if !reply.is_err_and(|failure| failure.code == Code::Timeout) {
            return;
        }
        let crashed = crashed(connection, tab);
        if !crashed && loading(connection, tab) {
            return;
        }
        self.tabs.remove(&tab.session);
        if connection.detach(&tab.session).is_err() {
            return;
        }
        if crashed {
            self.shared
                .lock()
                .found
                .push(Found::Crashed(tab.id.clone()));
        } else {
            self.stuck.push(tab.id.clone());
        }
    }
}

/// Whether the tab's renderer is gone. The browser answers `Inspector.enable` itself, and
/// reports a crashed tab before it answers.
fn crashed(connection: &mut Connection, tab: &Attached) -> bool {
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

/// Whether the tab is loading a new document. Chromium holds a session's calls to a page until
/// its navigation commits, as a dialog holds them, but reports the navigation as soon as the
/// session turns page events on.
fn loading(connection: &mut Connection, tab: &Attached) -> bool {
    let navigating = |event: &Event| {
        event.method == "Page.frameStartedNavigating"
            && event.session.as_deref() == Some(tab.session.as_str())
    };
    connection
        .wait_for(navigating, Duration::ZERO, "a navigation")
        .is_ok()
}

impl Dialogs {
    /// A guard that answers the next confirms and prompts with `plan`.
    pub(super) fn new(plan: Vec<Planned>) -> Self {
        let dialogs = Self::default();
        dialogs.shared.lock().plan = plan;
        dialogs
    }

    /// Turns on dialog events in the tab, then lets it run if it is held at its start: a new
    /// tab, or one a guard that was killed left held. Chromium handles both in order, so the
    /// tab cannot open a dialog the guard misses. Returns the number of the `Page.enable` call.
    fn arm(&mut self, out: &mut dyn Outbox, tab: &Attached) -> Result<u64> {
        let session = Some(tab.session.as_str());
        let enable = out.post("Page.enable", json!({}), session)?;
        out.post(RUN, json!({}), session)?;
        self.tabs.insert(tab.session.clone(), tab.id.clone());
        Ok(enable)
    }

    /// Dismisses the dialog holding a stuck tab by minimizing and restoring its window, then
    /// arms it again. Every stuck tab is detached first, as a popup and its opener share a
    /// renderer and either may hold the dialog.
    fn unstick(&mut self, connection: &mut Connection, id: &str) -> Result<()> {
        let window =
            connection.call("Browser.getWindowForTarget", json!({"targetId": id}), None)?;
        let restored = window.pointer("/bounds/windowState").cloned();
        for state in [
            json!("minimized"),
            restored.unwrap_or_else(|| json!("normal")),
        ] {
            let bounds =
                json!({"windowId": window.get("windowId"), "bounds": {"windowState": state}});
            connection.call("Browser.setWindowBounds", bounds, None)?;
        }
        let session = connection.attach(id)?;
        let id = id.to_owned();
        self.arm(
            connection,
            &Attached {
                session,
                id: id.clone(),
            },
        )?;
        self.shared.lock().found.push(Found::Held(id));
        Ok(())
    }

    /// Accepts `alert` and `beforeunload`; answers `confirm` and `prompt` with the planned
    /// answers in order, or dismisses them. When Chromium refuses the answer, as when another
    /// client answered first, the next dialog takes the same answer. A command asking what the
    /// guard found waits while it answers, so a dialog that held the command is listed with it.
    fn answer(&mut self, connection: &mut Connection, event: &Event) {
        if let Some((session, reply, answer)) = self.prepare(event) {
            let handled = connection.call("Page.handleJavaScriptDialog", reply, Some(&session));
            self.settle(answer, handled.is_ok());
        }
    }

    /// The session, `Page.handleJavaScriptDialog` parameters and answered dialog for a dialog
    /// in one of the guard's tabs; it counts as being answered from now on.
    fn prepare(&mut self, event: &Event) -> Option<(String, Value, Found)> {
        let session = event.session.clone().unwrap_or_default();
        let tab = self.tabs.get(&session).cloned()?;
        let said = |name| text(&event.params, name).unwrap_or_default();
        let kind = said("/type").to_owned();
        let planned = {
            let mut state = self.shared.lock();
            state.answering = true;
            let takes_plan = matches!(kind.as_str(), "confirm" | "prompt");
            takes_plan.then(|| state.take()).flatten()
        };
        let default = matches!(kind.as_str(), "alert" | "beforeunload");
        let accepted = planned.as_ref().map_or(default, |chosen| chosen.accept);
        let typed = planned.as_ref().and_then(|chosen| chosen.text.as_deref());
        let typed = typed.unwrap_or(said("/defaultPrompt"));
        let reply = json!({"accept": accepted, "promptText": typed});
        let answered = Found::Dialog {
            text: (accepted && kind == "prompt").then(|| typed.to_owned()),
            tab,
            kind,
            message: said("/message").to_owned(),
            accepted,
            planned: planned.is_some(),
        };
        Some((session, reply, answered))
    }

    /// Lists the dialog once Chromium took its answer, or gives its planned answer back for
    /// the next dialog.
    fn settle(&mut self, answered: Found, handled: bool) {
        let mut state = self.shared.lock();
        state.answering = !self.answering.is_empty();
        if handled {
            state.found.push(answered);
        } else if matches!(answered, Found::Dialog { planned: true, .. }) {
            state.taken = state.taken.saturating_sub(1);
        }
        self.shared.settled.notify_all();
    }
}
