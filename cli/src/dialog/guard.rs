//! The guard behind [`super::guarded`]: a thread with its own DevTools connection, attached to
//! every tab while a command runs, or for as long as a long-lived `batch` or `mcp` keeps it.
//!
//! Chromium reports a dialog only to sessions that had page events on when it opened, and a
//! later session's calls to that page hang. A tab with a dialog no session saw stays stuck,
//! except that Chrome dismisses a tab's dialog when the tab is hidden while no DevTools session
//! is attached to it. A tab held at its start for the guard stays held after the guard's
//! session goes, until some session lets it run.

mod answer;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

use super::Answered;
use crate::carried::Answer;
use crate::cdp::{Connection, Event};
use crate::failure::{Code, Result};
use crate::tab::field;

/// How long a command waits for its guard to attach to every tab, or to finish answering a
/// dialog.
const READY_WAIT: Duration = Duration::from_secs(10);
/// How long an open tab may take to answer the guard. One that takes longer is taken to be
/// held by a dialog that opened while no command ran.
const PROBE: Duration = Duration::from_secs(1);
/// How often the guard checks whether it should stop.
const POLL: Duration = Duration::from_millis(1);

const ATTACHED: &str = "Target.attachedToTarget";
const OPENED: &str = "Page.javascriptDialogOpening";
const RUN: &str = "Runtime.runIfWaitingForDebugger";

pub(super) struct Guard {
    ws_url: String,
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
}

/// What the guard's thread and the commands share.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// Signalled each time the guard finishes answering a dialog.
    settled: Condvar,
    stop: AtomicBool,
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
}

impl Guard {
    /// A guard attached to every tab of the browser at `ws_url`, answering the next confirm or
    /// prompt with `plan`; `None` when it could not attach in time.
    pub(super) fn start(ws_url: String, plan: Option<Answer>) -> Option<Self> {
        let state = Mutex::new(State {
            plan,
            ..State::default()
        });
        let shared = Arc::new(Shared {
            state,
            ..Shared::default()
        });
        let (ready, attached) = mpsc::channel();
        let (url, watched) = (ws_url.clone(), Arc::clone(&shared));
        let worker = thread::spawn(move || watch(&url, &watched, &ready));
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

    /// Whether this guard still watches the browser at `ws_url`.
    pub(super) fn watches(&self, ws_url: &str) -> bool {
        self.ws_url == ws_url && !self.worker.is_finished()
    }

    /// The dialogs answered since the last call, once one being answered now is done; from now
    /// on the next confirm or prompt takes `plan`.
    pub(super) fn swap(&self, plan: Option<Answer>) -> Vec<Answered> {
        let answering = |state: &mut State| state.answering;
        let waited =
            self.shared
                .settled
                .wait_timeout_while(self.shared.lock(), READY_WAIT, answering);
        let mut state = waited.unwrap_or_else(PoisonError::into_inner).0;
        state.plan = plan;
        std::mem::take(&mut state.answered)
    }

    pub(super) fn stop(self) -> Vec<Answered> {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.worker.join().ok();
        std::mem::take(&mut self.shared.lock().answered)
    }
}

/// Attaches to every tab, says on `ready` whether it could, then arms each tab that opens and
/// answers each dialog until told to stop or the browser goes away.
fn watch(ws_url: &str, shared: &Arc<Shared>, ready: &Sender<bool>) {
    let Ok(mut watcher) = Watcher::start(ws_url, Arc::clone(shared)) else {
        ready.send(false).ok();
        return;
    };
    ready.send(true).ok();
    while !shared.stop.load(Ordering::SeqCst) {
        let wanted = |event: &Event| event.method == ATTACHED || event.method == OPENED;
        match watcher.connection.wait_for(wanted, POLL, "dialog") {
            Ok(event) => watcher.handle(&event),
            Err(failure) if failure.code == Code::Timeout => {}
            Err(_) => break,
        }
    }
    watcher.release();
}

/// The guard's connection, the tab behind each of its sessions, and what it shares with the
/// commands.
struct Watcher {
    connection: Connection,
    tabs: HashMap<String, String>,
    shared: Arc<Shared>,
}

impl Watcher {
    /// Attaches to every tab now open and to each that opens later. Chromium reports the open
    /// ones before it answers `Target.setAutoAttach`, and holds a popup at its start until the
    /// guard lets it run, so the guard sees the popup's first dialog.
    fn start(ws_url: &str, shared: Arc<Shared>) -> Result<Self> {
        let mut connection = Connection::open(ws_url)?;
        let pages = json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
            "filter": [{"type": "page"}]});
        connection.call("Target.setAutoAttach", pages, None)?;
        let mut watcher = Self {
            connection,
            tabs: HashMap::new(),
            shared,
        };
        let mut stuck = Vec::new();
        let attached = |event: &Event| event.method == ATTACHED;
        while let Ok(event) = watcher
            .connection
            .wait_for(attached, Duration::ZERO, "tabs")
        {
            stuck.extend(Tab::of(&event).and_then(|tab| watcher.probe(tab).ok()?));
        }
        for tab in &stuck {
            watcher.unstick(tab).ok();
        }
        Ok(watcher)
    }

    fn handle(&mut self, event: &Event) {
        if event.method == OPENED {
            self.answer(event);
        } else if let Some(tab) = Tab::of(event) {
            self.arm(tab).ok();
        }
    }

    /// Arms an open tab. Returns the tab's id, once detached from it, when it does not answer
    /// in time: a dialog no session saw is holding it.
    fn probe(&mut self, tab: Tab) -> Result<Option<String>> {
        let (session, id) = (tab.session.clone(), tab.id.clone());
        let enable = self.arm(tab)?;
        match self.connection.reply(enable, "Page.enable", PROBE) {
            Err(failure) if failure.code == Code::Timeout => {
                self.tabs.remove(&session);
                let detach = json!({"sessionId": session});
                self.connection
                    .call("Target.detachFromTarget", detach, None)?;
                Ok(Some(id))
            }
            Ok(_) | Err(_) => Ok(None),
        }
    }

    /// Turns on dialog events in the tab, then lets it run if it is held at its start: a new
    /// tab, or one a guard that was killed left held. Chromium handles both in order, so the
    /// tab cannot open a dialog the guard misses. Returns the number of the `Page.enable` call.
    fn arm(&mut self, tab: Tab) -> Result<u64> {
        let session = Some(tab.session.as_str());
        let enable = self.connection.send("Page.enable", json!({}), session)?;
        self.connection.send(RUN, json!({}), session)?;
        self.tabs.insert(tab.session, tab.id);
        Ok(enable)
    }

    /// Dismisses the dialog holding a stuck tab by minimizing and restoring its window, then
    /// arms it again. Every stuck tab is detached first, as a popup and its opener share a
    /// renderer and either may hold the dialog.
    fn unstick(&mut self, id: &str) -> Result<()> {
        let window =
            self.connection
                .call("Browser.getWindowForTarget", json!({"targetId": id}), None)?;
        let restored = window.pointer("/bounds/windowState").cloned();
        let restored = restored.unwrap_or_else(|| json!("normal"));
        for state in [json!("minimized"), restored] {
            let bounds =
                json!({"windowId": window.get("windowId"), "bounds": {"windowState": state}});
            self.connection
                .call("Browser.setWindowBounds", bounds, None)?;
        }
        let session = self.attach(id)?;
        self.arm(Tab {
            session,
            id: id.to_owned(),
        })?;
        self.shared.lock().answered.push(Answered {
            tab: id.to_owned(),
            seen: None,
        });
        Ok(())
    }

    /// Answers the dialogs already reported, stops holding new tabs, then lets each tab held
    /// since the last event run. Turning auto-attach off detaches every session it made, so
    /// each of those tabs runs through a session of its own.
    fn release(&mut self) {
        let opened = |event: &Event| event.method == OPENED;
        while let Ok(event) = self.connection.wait_for(opened, Duration::ZERO, "dialog") {
            self.answer(&event);
        }
        let off = json!({"autoAttach": false, "waitForDebuggerOnStart": false, "flatten": true});
        if self
            .connection
            .call("Target.setAutoAttach", off, None)
            .is_err()
        {
            return;
        }
        let attached = |event: &Event| event.method == ATTACHED;
        while let Ok(event) = self.connection.wait_for(attached, Duration::ZERO, "tabs") {
            self.run(&event).ok();
        }
    }

    /// Lets the tab of an `attachedToTarget` event whose session is gone run.
    fn run(&mut self, event: &Event) -> Result<Value> {
        let id = field(&event.params, "/targetInfo/targetId", ATTACHED)?;
        let session = self.attach(&id)?;
        self.connection.call(RUN, json!({}), Some(&session))
    }

    fn attach(&mut self, id: &str) -> Result<String> {
        let target = json!({"targetId": id, "flatten": true});
        let attached = self
            .connection
            .call("Target.attachToTarget", target, None)?;
        field(&attached, "/sessionId", "Target.attachToTarget")
    }
}

/// A tab Chromium attached the guard to: the session, and the tab's id.
struct Tab {
    session: String,
    id: String,
}

impl Tab {
    fn of(event: &Event) -> Option<Self> {
        let text = |pointer| event.params.pointer(pointer).and_then(Value::as_str);
        Some(Self {
            session: text("/sessionId")?.to_owned(),
            id: text("/targetInfo/targetId")?.to_owned(),
        })
    }
}
