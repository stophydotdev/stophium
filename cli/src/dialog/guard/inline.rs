//! The guard of a plain command, run on the command's own connection rather than on a thread
//! and connection of its own: the connection attaches to every tab as the watch would, then
//! answers dialogs and arms new tabs as it reads, whatever call it waits for. The command uses
//! the sessions the guard attached, and its other connections share this one. Riders, such as
//! the network recorder, run on it too.

mod shared;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{ANSWER_WAIT, Dialogs, Found, PROBE, Planned};
use crate::cdp::{Answered, Call, Connection, Event, Outbox, field};
use crate::failure::Result;
use crate::session::{Record, Store};
use crate::tab::Attached;
use crate::watch::{self, Handler, RUN};
use shared::Shared;

/// How often [`pump`] looks again at what it waits for.
const TICK: Duration = Duration::from_millis(10);

thread_local! {
    /// The guard of the command this thread runs.
    static GUARD: RefCell<Option<Guard>> = const { RefCell::new(None) };
}

/// What else runs on a plain command's connection beside its guard: a watch that turns
/// something on in each tab before the command acts, reads what Chromium sends as the
/// connection reads it, and is done once the answers it waits for came.
pub(crate) trait Rider {
    /// The calls each tab takes before it runs.
    fn calls(&self) -> Vec<Call>;
    /// Takes note of a tab the guard attached.
    fn attach(&mut self, tab: &Attached);
    /// Reads an event as soon as the connection reads it, sending what it needs without
    /// waiting.
    fn event(&mut self, out: &mut dyn Outbox, event: &Event);
    /// Takes the answer to a command it sent, as JSON text or Chromium's error; true when it
    /// was one.
    fn answer(&mut self, id: u64, result: Answered<'_>) -> bool;
    /// Whether answers it waits for are still on their way.
    fn busy(&self) -> bool;
}

/// A rider the command keeps a hold of too.
pub(crate) type Ridden = Rc<RefCell<dyn Rider>>;

/// A plain command's guard: waiting for the command to connect, with the answers planned for
/// the next confirms and prompts and its riders, or running on the connection.
enum Guard {
    Waiting(Vec<Planned>, Vec<Ridden>),
    On(Connection, Shared),
}

/// Guards the connection the command opens next: see [`running`].
pub(in crate::dialog) fn wait(plan: Vec<Planned>) {
    GUARD.set(Some(Guard::Waiting(plan, Vec::new())));
}

/// Lets the plan of the command's guard, once it runs, answer the dialogs of `tab` and the tabs
/// it opens.
pub(in crate::dialog) fn act_on(tab: &str) {
    GUARD.with_borrow(|guard| {
        if let Some(Guard::On(_, shared)) = guard {
            shared.dialogs.borrow().shared.act_on(tab);
        }
    });
}

/// Runs `rider` on the connection of the command's guard once it starts; false when no guard
/// waits for the command to connect.
pub(crate) fn ride(rider: Ridden) -> bool {
    GUARD.with_borrow_mut(|guard| match guard {
        Some(Guard::Waiting(_, riders)) => {
            riders.push(rider);
            true
        }
        Some(Guard::On(..)) | None => false,
    })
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

/// Reads the guard's connection for `limit` at most, until `done`.
pub(crate) fn pump(limit: Duration, done: impl Fn() -> bool) {
    let Some(mut connection) = connection() else {
        return;
    };
    let deadline = Instant::now() + limit;
    while !done() && Instant::now() < deadline {
        if connection.read_until(TICK, "requests", &done).is_err() {
            return;
        }
    }
}

/// Starts the waiting guard on `connection`. One that cannot attach guards nothing.
fn start(connection: &Connection) {
    let waiting = GUARD.with_borrow_mut(|guard| match guard.take() {
        Some(Guard::Waiting(plan, riders)) => Some((plan, riders)),
        other => {
            *guard = other;
            None
        }
    });
    let Some((plan, riders)) = waiting else {
        return;
    };
    let mut connection = connection.clone();
    let shared = Shared {
        dialogs: Rc::new(RefCell::new(Dialogs::new(plan))),
        riders,
        releasing: Rc::new(Cell::new(false)),
    };
    if attach(&mut connection, &shared).is_ok() {
        connection.set_inline(Box::new(shared.clone()));
        GUARD.set(Some(Guard::On(connection, shared)));
    }
}

/// Attaches the guard to every tab, as a watch would, with the riders' calls and the command's
/// first calls sent early beside it: the tab list, and each tab's frame tree. The command uses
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
        let mut riding = Vec::new();
        for (method, params) in shared.calls(&tab) {
            riding.push(connection.early(method, params, session)?);
        }
        connection.send(RUN, json!({}), session)?;
        connection.early("Page.getFrameTree", json!({}), session)?;
        let dialogs = &mut shared.dialogs.borrow_mut();
        dialogs.tabs.insert(tab.session.clone(), tab.id.clone());
        if let Some(opener) = watch::opener(&event) {
            dialogs.openers.insert(tab.id.clone(), opener.to_owned());
        }
        open.push((tab, enable, riding));
    }
    let started = Instant::now();
    let left = || PROBE.saturating_sub(started.elapsed());
    for (tab, enable, riding) in open {
        let reply = connection.answered_early(enable, left());
        shared.dialogs.borrow_mut().probe(connection, &tab, reply);
        for id in riding {
            connection.answered_early(id, left()).ok();
        }
    }
    shared.dialogs.borrow_mut().ready(connection);
    Ok(())
}

/// Stops the command's guard once the answers it and its riders sent are taken: stops holding
/// new tabs, which detaches every session the guard made, and lets each tab held since then
/// run through a session of its own. Returns what the guard found.
pub(in crate::dialog) fn finish() -> Vec<Found> {
    let Some(Guard::On(mut connection, shared)) = GUARD.take() else {
        return Vec::new();
    };
    let busy = || {
        let riding = shared.riders.iter().any(|rider| rider.borrow().busy());
        riding || shared.dialogs.borrow().answering()
    };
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
    found.swap(Vec::new())
}

impl Dialogs {
    /// [`Dialogs::answer`], without waiting for Chromium to take the answer: the connection
    /// settles it as it reads the answer. A dialog that takes the plan waits while a planned
    /// answer is on its way, so one Chromium refuses is given back before the next is taken;
    /// the others are answered at once.
    fn post(&mut self, out: &mut dyn Outbox, event: &Event) {
        let planned = |answer: &Found| matches!(answer, Found::Dialog { planned: true, .. });
        let asked = self.asked(event);
        let takes_plan =
            asked.is_some_and(|(tab, kind)| self.takes_plan(&self.shared.lock(), tab, kind));
        if self.answering.values().any(planned) && takes_plan {
            self.waiting.push(event.clone());
            return;
        }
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

    /// Answers the confirms and prompts that waited, once the answer they waited for settled.
    fn resume(&mut self, out: &mut dyn Outbox) {
        for event in std::mem::take(&mut self.waiting) {
            self.post(out, &event);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Dialogs, Planned};
    use crate::cdp::{Event, Outbox};
    use crate::failure::Result;

    /// The tab sessions and answers the guard posted, in order.
    #[derive(Default)]
    struct Posted(Vec<(String, Value)>);

    impl Outbox for Posted {
        fn post(&mut self, _: &str, params: Value, session: Option<&str>) -> Result<u64> {
            self.0.push((
                session.unwrap_or_default().to_owned(),
                params["accept"].clone(),
            ));
            Ok(u64::try_from(self.0.len()).unwrap_or_default())
        }

        fn adopt(&mut self, _: &str, _: &str) {}
    }

    /// While the acting tab's planned answer is on its way, its next confirm waits for it, and
    /// another tab's confirm is dismissed at once.
    #[test]
    fn only_a_dialog_that_takes_the_plan_waits_for_a_planned_answer_on_its_way() {
        let accept = Planned {
            accept: true,
            text: None,
        };
        let mut dialogs = Dialogs::new(vec![accept]);
        for (session, tab) in [("acting", "A"), ("other", "B")] {
            dialogs.tabs.insert(session.to_owned(), tab.to_owned());
        }
        dialogs.shared.act_on("A");
        let mut posted = Posted::default();
        for session in ["acting", "acting", "other"] {
            let confirm = Event {
                method: "Page.javascriptDialogOpening".to_owned(),
                session: Some(session.to_owned()),
                params: json!({"type": "confirm"}),
            };
            dialogs.post(&mut posted, &confirm);
        }
        let answered = [("acting", true), ("other", false)]
            .map(|(tab, accepted)| (tab.to_owned(), json!(accepted)));
        assert_eq!(posted.0, answered);
        assert_eq!(dialogs.waiting.len(), 1);
    }
}
