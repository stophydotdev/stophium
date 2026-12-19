mod shared;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{ANSWER_WAIT, Dialogs, Found, PROBE, Planned};
use crate::browser::tab::Attached;
use crate::cdp::{Answered, Call, Connection, Event, Outbox, field};
use crate::cli::session::{Record, Store};
use crate::cli::watch::{self, Handler, RUN};
use crate::failure::Result;
use shared::Shared;

const TICK: Duration = Duration::from_millis(10);

thread_local! {
    static GUARD: RefCell<Option<Guard>> = const { RefCell::new(None) };
}

pub(crate) trait Rider {
    fn calls(&self) -> Vec<Call>;
    fn attach(&mut self, tab: &Attached);
    fn event(&mut self, out: &mut dyn Outbox, event: &Event);
    fn answer(&mut self, id: u64, result: Answered<'_>) -> bool;
    fn busy(&self) -> bool;
}

pub(crate) type Ridden = Rc<RefCell<dyn Rider>>;

enum Guard {
    Waiting(Vec<Planned>, Vec<Ridden>),
    On(Connection, Shared),
}

pub(in super::super) fn wait(plan: Vec<Planned>) {
    GUARD.set(Some(Guard::Waiting(plan, Vec::new())));
}

pub(in super::super) fn act_on(tab: &str) {
    GUARD.with_borrow(|guard| {
        if let Some(Guard::On(_, shared)) = guard {
            shared.dialogs.borrow().shared.act_on(tab);
        }
    });
}

pub(crate) fn ride(rider: Ridden) -> bool {
    GUARD.with_borrow_mut(|guard| match guard {
        Some(Guard::Waiting(_, riders)) => {
            riders.push(rider);
            true
        }
        Some(Guard::On(..)) | None => false,
    })
}

fn connection() -> Option<Connection> {
    GUARD.with_borrow(|guard| match guard {
        Some(Guard::On(connection, _)) => Some(connection.clone()),
        Some(Guard::Waiting(..)) | None => None,
    })
}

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
            dialogs.opened(&tab.id, opener);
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

pub(in super::super) fn finish() -> Vec<Found> {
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
