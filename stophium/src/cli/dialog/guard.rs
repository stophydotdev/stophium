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
use crate::browser::tab::Attached;
use crate::cdp::{Connection, Event, Outbox, text};
use crate::cli::carried::Answer as Planned;
use crate::cli::watch::{self, Handler, RUN, Watch};
use crate::failure::{Code, Result};

const ANSWER_WAIT: Duration = Duration::from_secs(10);
const PROBE: Duration = Duration::from_secs(1);

pub(crate) type Kept = watch::Kept<Shared>;

pub(super) fn start(ws_url: &str, plan: Vec<Planned>) -> Option<Watch<Shared>> {
    let dialogs = Dialogs::new(plan);
    Watch::start(ws_url, Arc::clone(&dialogs.shared), dialogs)
}

#[derive(Default)]
pub(super) struct Dialogs {
    pub(super) shared: Arc<Shared>,
    tabs: HashMap<String, String>,
    openers: HashMap<String, String>,
    stuck: Vec<String>,
    answering: HashMap<u64, Found>,
    waiting: Vec<Event>,
}

impl Handler for Dialogs {
    const HOLD: bool = true;

    fn opened(&mut self, id: &str, opener: &str) {
        self.openers.insert(id.to_owned(), opener.to_owned());
    }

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

/// The browser answers `Inspector.enable` itself, and reports a crashed tab before it answers.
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

/// Chromium holds a session's calls to a page until its navigation commits, as a dialog holds
/// them, but reports the navigation as soon as the session turns page events on.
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
    pub(super) fn new(plan: Vec<Planned>) -> Self {
        let dialogs = Self::default();
        dialogs.shared.lock().plan = plan;
        dialogs
    }

    /// Chromium handles both calls in order, so the tab cannot open a dialog the guard misses.
    fn arm(&mut self, out: &mut dyn Outbox, tab: &Attached) -> Result<u64> {
        let session = Some(tab.session.as_str());
        let enable = out.post("Page.enable", json!({}), session)?;
        out.post(RUN, json!({}), session)?;
        self.tabs.insert(tab.session.clone(), tab.id.clone());
        Ok(enable)
    }

    fn answering(&self) -> bool {
        !self.answering.is_empty() || !self.waiting.is_empty()
    }

    /// Every stuck tab is detached first, as a popup and its opener share a renderer and either
    /// may hold the dialog.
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

    fn answer(&mut self, connection: &mut Connection, event: &Event) {
        if let Some((session, reply, answer)) = self.prepare(event) {
            let handled = connection.call("Page.handleJavaScriptDialog", reply, Some(&session));
            self.settle(answer, handled.is_ok());
        }
    }

    /// Whether it takes the plan is judged under the lock that takes the answer, as the kept
    /// guard of `batch` and `mcp` runs beside the commands, and the next one may plan for another
    /// tab between.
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

    fn asked<'event>(&'event self, event: &'event Event) -> Option<(&'event String, &'event str)> {
        let tab = self.tabs.get(event.session.as_deref()?)?;
        Some((tab, text(&event.params, "/type").unwrap_or_default()))
    }

    fn takes_plan(&self, state: &State, tab: &str, kind: &str) -> bool {
        let asks = matches!(kind, "confirm" | "prompt");
        let opener = |id: &&str| self.openers.get(*id).map(String::as_str);
        let mut line = iter::successors(Some(tab), opener);
        asks && state
            .acting
            .as_deref()
            .is_some_and(|acting| line.any(|id| id == acting))
    }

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
