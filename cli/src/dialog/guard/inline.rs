//! The guard of a plain command, run on the command's own connection rather than on a thread
//! and connection of its own: the connection attaches to every tab as the watch would, then
//! answers dialogs and arms new tabs as it reads, whatever call it waits for. The command uses
//! the sessions the guard attached, and its other connections share this one.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{ANSWER_WAIT, Dialogs, Found, PROBE, Planned};
use crate::cdp::{Connection, Event, Inline, Outbox};
use crate::failure::Result;
use crate::session::{Record, Store};
use crate::tab::Attached;
use crate::watch::{self, Handler, RUN, Watching};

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

/// The guard, held both by the connection, as it reads, and by the command, around it.
#[derive(Clone)]
struct Shared(Rc<RefCell<Dialogs>>);

/// Guards the connection the command opens next: see [`running`].
pub(in crate::dialog) fn wait(plan: Option<Planned>) {
    GUARD.set(Some(Guard::Waiting(plan)));
}

/// The session's running browser and record, through the connection the command's guard runs
/// on once it runs; else a new connection, which a waiting guard then starts on.
pub(crate) fn running(store: &Store, name: &str) -> Result<Option<(Record, Connection)>> {
    let guarded = GUARD.with_borrow(|guard| match guard {
        Some(Guard::On(connection, _)) => Some(connection.clone()),
        Some(Guard::Waiting(_)) | None => None,
    });
    if let Some(connection) = guarded {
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
    let waiting = GUARD.with_borrow(|guard| matches!(guard, Some(Guard::Waiting(_))));
    let connection = waiting.then(|| Connection::open(ws_url).ok()).flatten()?;
    start(&connection);
    Some(connection)
}

/// Starts the waiting guard on `connection`. One that cannot attach guards nothing.
fn start(connection: &Connection) {
    let Some(Guard::Waiting(plan)) = GUARD.take() else {
        return;
    };
    let mut connection = connection.clone();
    let mut dialogs = Dialogs::new(plan);
    if attach(&mut connection, &mut dialogs).is_ok() {
        let shared = Shared(Rc::new(RefCell::new(dialogs)));
        connection.set_inline(Box::new(shared.clone()));
        GUARD.set(Some(Guard::On(connection, shared)));
    }
}

/// Attaches the guard to every tab, as a watch would, with the command's first calls sent
/// early beside it: the tab list, and each tab's frame tree. The command uses the guard's
/// sessions. Every tab is armed before any is probed, so their round trips overlap.
fn attach(connection: &mut Connection, dialogs: &mut Dialogs) -> Result<()> {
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
        dialogs.tabs.insert(tab.session.clone(), tab.id.clone());
        open.push((tab, enable));
    }
    let started = Instant::now();
    for (tab, enable) in open {
        let left = PROBE.saturating_sub(started.elapsed());
        let reply = connection.answered_early(enable, left);
        dialogs.probe(connection, &tab, reply);
    }
    dialogs.ready(connection);
    Ok(())
}

/// Stops the command's guard once the answers it sent are taken, and lets the tabs it held
/// run; returns what it found.
pub(in crate::dialog) fn finish() -> Vec<Found> {
    let Some(Guard::On(mut connection, shared)) = GUARD.take() else {
        return Vec::new();
    };
    let answering = || shared.0.borrow().answering();
    connection
        .read_until(ANSWER_WAIT, "dialogs", || !answering())
        .ok();
    connection.take_inline();
    Watching::new(connection, shared.clone()).release();
    let found = Arc::clone(&shared.0.borrow().shared);
    found.swap(None)
}

impl Handler for Shared {
    const HOLD: bool = Dialogs::HOLD;

    fn attach(&mut self, connection: &mut Connection, tab: &Attached, open: bool) {
        self.0.borrow_mut().attach(connection, tab, open);
    }

    fn ready(&mut self, connection: &mut Connection) {
        self.0.borrow_mut().ready(connection);
    }

    fn event(&mut self, connection: &mut Connection, event: &Event) {
        Handler::event(&mut *self.0.borrow_mut(), connection, event);
    }
}

impl Inline for Shared {
    /// Answers a dialog in one of its tabs, and arms a tab Chromium holds at its start, as
    /// the watch's thread would.
    fn event(&mut self, out: &mut dyn Outbox, event: &Event) -> bool {
        let dialogs = &mut *self.0.borrow_mut();
        match event.method.as_str() {
            "Page.javascriptDialogOpening" => {
                dialogs.post(out, event);
                true
            }
            "Target.attachedToTarget" => dialogs.arm_held(out, event),
            _ => false,
        }
    }

    fn answer(&mut self, id: u64, ok: bool) -> bool {
        let dialogs = &mut *self.0.borrow_mut();
        let Some(answer) = dialogs.answering.remove(&id) else {
            return false;
        };
        dialogs.settle(answer, ok);
        true
    }
}

impl Dialogs {
    /// [`Dialogs::answer`], without waiting for Chromium to take the answer: [`Inline::answer`]
    /// settles it.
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

    /// Arms a tab Chromium attached and holds at its start, and uses its session for the
    /// command's calls too; false for any other attach.
    fn arm_held(&mut self, out: &mut dyn Outbox, event: &Event) -> bool {
        let held = event.params.get("waitingForDebugger") == Some(&Value::Bool(true));
        let Some(tab) = watch::attached_to(event).filter(|_| held) else {
            return false;
        };
        out.adopt(&tab.id, &tab.session);
        self.arm(out, &tab).is_ok()
    }

    /// Whether answers it sent without waiting are still on their way.
    fn answering(&self) -> bool {
        !self.answering.is_empty()
    }
}
