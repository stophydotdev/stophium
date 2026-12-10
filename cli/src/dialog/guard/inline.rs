//! The guard of a plain command, run on the command's own connection rather than on a thread
//! and connection of its own: the connection attaches to every tab as the watch would, then
//! answers dialogs and arms new tabs as it reads, whatever call it waits for. The command uses
//! the sessions the guard attached, and its other connections share this one.

mod shared;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{ANSWER_WAIT, Dialogs, Found, PROBE, Planned};
use crate::cdp::{Connection, Event, Outbox, field};
use crate::failure::Result;
use crate::session::{Record, Store};
use crate::watch::{self, Handler, RUN};
use shared::Shared;

thread_local! {
    /// The guard of the command this thread runs.
    static GUARD: RefCell<Option<Guard>> = const { RefCell::new(None) };
}

/// A plain command's guard: waiting for the command to connect, with the plan for the next
/// confirm or prompt, or running on the connection.
enum Guard {
    Waiting(Option<Planned>),
    On(Connection, Shared),
}

/// Guards the connection the command opens next: see [`running`].
pub(in crate::dialog) fn wait(plan: Option<Planned>) {
    GUARD.set(Some(Guard::Waiting(plan)));
}

/// The connection the command's guard runs on, once it runs.
fn connection() -> Option<Connection> {
    GUARD.with_borrow(|guard| match guard {
        Some(Guard::On(connection, _)) => Some(connection.clone()),
        Some(Guard::Waiting(..)) | None => None,
    })
}

/// The session's running browser and record, through the connection the command's guard runs
/// on once it runs; else a new connection, which a waiting guard then starts on.
pub(crate) fn running(store: &Store, name: &str) -> Result<Option<(Record, Connection)>> {
    if let Some(connection) = connection() {
        return Ok(store.load(name)?.map(|record| (record, connection)));
    }
    let running = store.running(name)?;
    if let Some((_, connection)) = &running {
        start(connection);
    }
    Ok(running)
}

/// A connection to the browser at `ws_url` that the command's waiting guard runs on; `None`
/// when no guard waits or it cannot connect.
pub(crate) fn guarding(ws_url: &str) -> Option<Connection> {
    let waiting = GUARD.with_borrow(|guard| matches!(guard, Some(Guard::Waiting(..))));
    let connection = waiting.then(|| Connection::open(ws_url).ok()).flatten()?;
    start(&connection);
    Some(connection)
}

/// Starts the waiting guard on `connection`. One that cannot attach guards nothing.
fn start(connection: &Connection) {
    let waiting = GUARD.with_borrow_mut(|guard| match guard.take() {
        Some(Guard::Waiting(plan)) => Some(plan),
        other => {
            *guard = other;
            None
        }
    });
    let Some(plan) = waiting else {
        return;
    };
    let mut connection = connection.clone();
    let shared = Shared {
        dialogs: Rc::new(RefCell::new(Dialogs::new(plan))),
        releasing: Rc::new(Cell::new(false)),
    };
    if attach(&mut connection, &shared).is_ok() {
        connection.set_inline(Box::new(shared.clone()));
        GUARD.set(Some(Guard::On(connection, shared)));
    }
}

/// Attaches the guard to every tab, as a watch would, with the command's first calls sent
/// early beside it: the tab list, and each tab's frame tree. The command uses
/// the guard's sessions. Every tab is armed before any is probed, so their round trips overlap.
fn attach(connection: &mut Connection, shared: &Shared) -> Result<()> {
    connection.early("Target.getTargets", json!({}), None)?;
    let pages = json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
        "filter": [{"type": "page"}]});
    connection.call("Target.setAutoAttach", pages, None)?;
    let attached = |event: &Event| event.method == "Target.attachedToTarget";
    let mut open = Vec::new();
    while let Ok(event) = connection.wait_for(attached, Duration::ZERO, "tabs") {
        let Some(tab) = watch::attached_to(&event) else {
            continue;
        };
        connection.adopt(&tab.id, &tab.session);
        let session = Some(tab.session.as_str());
        let enable = connection.early("Page.enable", json!({}), session)?;
        connection.send(RUN, json!({}), session)?;
        connection.early("Page.getFrameTree", json!({}), session)?;
        let dialogs = &mut shared.dialogs.borrow_mut();
        dialogs.tabs.insert(tab.session.clone(), tab.id.clone());
        open.push((tab, enable));
    }
    let started = Instant::now();
    let left = || PROBE.saturating_sub(started.elapsed());
    for (tab, enable) in open {
        let reply = connection.answered_early(enable, left());
        shared.dialogs.borrow_mut().probe(connection, &tab, reply);
    }
    shared.dialogs.borrow_mut().ready(connection);
    Ok(())
}

/// Stops the command's guard once the answers it sent are taken: stops holding
/// new tabs, which detaches every session the guard made, and lets each tab held since then
/// run through a session of its own. Returns what the guard found.
pub(in crate::dialog) fn finish() -> Vec<Found> {
    let Some(Guard::On(mut connection, shared)) = GUARD.take() else {
        return Vec::new();
    };
    let busy = || shared.dialogs.borrow().answering();
    let settled = connection.read_until(ANSWER_WAIT, "dialogs", || !busy());
    shared.releasing.set(true);
    let off = json!({"autoAttach": false, "waitForDebuggerOnStart": false, "flatten": true});
    let released = settled.and_then(|()| connection.call("Target.setAutoAttach", off, None));
    connection.take_inline();
    let attached = |event: &Event| event.method == "Target.attachedToTarget";
    while released.is_ok()
        && let Ok(event) = connection.wait_for(attached, Duration::ZERO, "tabs")
    {
        let held = field(
            &event.params,
            "/targetInfo/targetId",
            "Target.attachedToTarget",
        );
        held.and_then(|id| connection.attach(&id))
            .and_then(|session| connection.call(RUN, json!({}), Some(&session)))
            .ok();
    }
    let found = Arc::clone(&shared.dialogs.borrow().shared);
    found.swap(None)
}

impl Dialogs {
    /// [`Dialogs::answer`], without waiting for Chromium to take the answer: the connection
    /// settles it as it reads the answer.
    fn post(&mut self, out: &mut dyn Outbox, event: &Event) {
        let Some((session, reply, answer)) = self.prepare(event) else {
            return;
        };
        match out.post("Page.handleJavaScriptDialog", reply, Some(&session)) {
            Ok(id) => {
                self.answering.insert(id, answer);
            }
            Err(_) => self.settle(answer, false),
        }
    }

    /// Whether answers it sent without waiting are still on their way.
    fn answering(&self) -> bool {
        !self.answering.is_empty()
    }
}
