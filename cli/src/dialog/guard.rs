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
mod plan;
#[cfg(test)]
mod tests;

pub(crate) use inline::{Rider, pump, ride, running};
pub(super) use inline::{act_on, finish, wait};
pub(crate) use plan::Shared;
use plan::State;

use std::collections::HashMap;
use std::iter;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::Found;
use crate::carried::Answer as Planned;
use crate::cdp::{Connection, Event, Outbox, text};
use crate::failure::{Code, Result};
use crate::tab::Attached;
use crate::watch::{self, Handler, Opened, RUN, Watch};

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

/// The guard's side of the watch: the tab behind each of its sessions, the tab that opened
/// each tab, the open tabs a dialog no session saw is holding, the answers it sent without
/// waiting, each as the dialog it lists once Chromium takes it, and the confirms and prompts
/// that wait until a planned answer on its way is taken or refused.
#[derive(Default)]
pub(crate) struct Dialogs {
    pub(super) shared: Arc<Shared>,
    tabs: HashMap<String, String>,
    openers: HashMap<String, String>,
    stuck: Vec<String>,
    answering: HashMap<u64, Found>,
    waiting: Vec<Event>,
}

impl Handler for Dialogs {
    const HOLD: bool = true;

    /// Notes the tab's opener, arms the tab, and probes it when it was open as the guard
    /// started.
    fn attach(&mut self, connection: &mut Connection, opened: &Opened) {
        let tab = &opened.tab;
        if let Some(opener) = &opened.opener {
            self.openers.insert(tab.id.clone(), opener.clone());
        }
        if let Ok(enable) = self.arm(connection, tab)
            && opened.open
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

    /// A guard that shares `shared` with the commands.
    pub(crate) fn sharing(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            ..Self::default()
        }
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

    /// Whether answers it sent without waiting, or dialogs waiting to be answered, are left.
    fn answering(&self) -> bool {
        !self.answering.is_empty() || !self.waiting.is_empty()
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
    /// answers in order in the tab the command acts on and the tabs it opened, and dismisses
    /// the others. When Chromium refuses the answer, as when another client answered first,
    /// the next dialog takes the same answer. A command asking what the guard found waits
    /// while it answers, so a dialog that held the command is listed with it.
    fn answer(&mut self, connection: &mut Connection, event: &Event) {
        if let Some((session, reply, answer)) = self.prepare(event) {
            let handled = connection.call("Page.handleJavaScriptDialog", reply, Some(&session));
            self.settle(answer, handled.is_ok());
        }
    }

    /// The session, `Page.handleJavaScriptDialog` parameters and answered dialog for a dialog
    /// in one of the guard's tabs; it counts as being answered from now on. Whether it takes
    /// the plan is judged under the lock that takes the answer, as the kept guard of `batch`
    /// and `mcp` runs beside the commands, and the next one may plan for another tab between.
    fn prepare(&mut self, event: &Event) -> Option<(String, Value, Found)> {
        let (tab, kind) = self.asked(event)?;
        let session = event.session.clone().unwrap_or_default();
        let said = |name| text(&event.params, name).unwrap_or_default();
        let planned = {
            let mut state = self.shared.lock();
            state.answering = true;
            let takes_plan = self.takes_plan(&state, tab, kind);
            takes_plan.then(|| state.take()).flatten()
        };
        let default = matches!(kind, "alert" | "beforeunload");
        let accepted = planned.as_ref().map_or(default, |chosen| chosen.accept);
        let typed = planned.as_ref().and_then(|chosen| chosen.text.as_deref());
        let reply =
            json!({"accept": accepted, "promptText": typed.unwrap_or(said("/defaultPrompt"))});
        let answered = Found::Dialog {
            tab: tab.clone(),
            kind: kind.to_owned(),
            message: said("/message").to_owned(),
            accepted,
            planned: planned.is_some(),
        };
        Some((session, reply, answered))
    }

    /// The guard's tab the dialog `event` opens in, and the dialog's kind.
    fn asked<'event>(&'event self, event: &'event Event) -> Option<(&'event String, &'event str)> {
        let tab = self.tabs.get(event.session.as_deref()?)?;
        Some((tab, text(&event.params, "/type").unwrap_or_default()))
    }

    /// Whether a dialog of `kind` in `tab` takes the plan `state` holds: a confirm or prompt
    /// in the tab the command acts on, or in a tab it opened, at any depth.
    fn takes_plan(&self, state: &State, tab: &str, kind: &str) -> bool {
        let asks = matches!(kind, "confirm" | "prompt");
        let opener = |id: &&str| self.openers.get(*id).map(String::as_str);
        let mut line = iter::successors(Some(tab), opener);
        asks && state
            .acting
            .as_deref()
            .is_some_and(|acting| line.any(|id| id == acting))
    }

    /// Lists the dialog once Chromium took its answer, or gives its planned answer back for
    /// the next dialog.
    fn settle(&mut self, answered: Found, handled: bool) {
        let mut state = self.shared.lock();
        state.answering = self.answering();
        if handled {
            state.found.push(answered);
        } else if matches!(answered, Found::Dialog { planned: true, .. }) {
            state.taken = state.taken.saturating_sub(1);
        }
        self.shared.settled.notify_all();
    }
}
