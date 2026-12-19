use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::{Value, json};

use super::{Dialogs, Ridden};
use crate::browser::tab::Attached;
use crate::cdp::{Answered, Call, Event, Inline, Outbox};
use crate::cli::watch::{self, Handler, RUN};

#[derive(Clone)]
pub(super) struct Shared {
    pub(super) dialogs: Rc<RefCell<Dialogs>>,
    pub(super) riders: Vec<Ridden>,
    pub(super) releasing: Rc<Cell<bool>>,
}

impl Shared {
    pub(super) fn calls(&self, tab: &Attached) -> Vec<Call> {
        let mut calls = Vec::new();
        for rider in &self.riders {
            rider.borrow_mut().attach(tab);
            calls.extend(rider.borrow().calls());
        }
        calls
    }

    fn arm_held(&self, out: &mut dyn Outbox, event: &Event) -> bool {
        let held = event.params.get("waitingForDebugger") == Some(&Value::Bool(true));
        let Some(tab) = watch::attached_to(event).filter(|_| held) else {
            return false;
        };
        out.adopt(&tab.id, &tab.session);
        let session = Some(tab.session.as_str());
        let enabled = out.post("Page.enable", json!({}), session);
        for (method, params) in self.calls(&tab) {
            out.post(method, params, session).ok();
        }
        let dialogs = &mut self.dialogs.borrow_mut();
        dialogs.tabs.insert(tab.session.clone(), tab.id.clone());
        if let Some(opener) = watch::opener(event) {
            dialogs.opened(&tab.id, opener);
        }
        enabled
            .and_then(|_| out.post(RUN, json!({}), session))
            .is_ok()
    }
}

impl Inline for Shared {
    fn event(&mut self, out: &mut dyn Outbox, event: &Event) -> bool {
        for rider in &self.riders {
            rider.borrow_mut().event(out, event);
        }
        match event.method.as_str() {
            "Page.javascriptDialogOpening" => {
                self.dialogs.borrow_mut().post(out, event);
                true
            }
            "Target.attachedToTarget" if !self.releasing.get() => self.arm_held(out, event),
            _ => false,
        }
    }

    fn keeps(&self, method: &str) -> bool {
        let calls = self.riders.iter().flat_map(|rider| rider.borrow().calls());
        calls.into_iter().any(|(called, _)| called == method)
    }

    fn answer(&mut self, out: &mut dyn Outbox, id: u64, result: Answered<'_>) -> bool {
        let rode = self
            .riders
            .iter()
            .any(|rider| rider.borrow_mut().answer(id, result));
        let dialogs = &mut *self.dialogs.borrow_mut();
        let Some(answer) = dialogs.answering.remove(&id) else {
            return rode;
        };
        dialogs.settle(answer, result.is_ok());
        dialogs.resume(out);
        true
    }
}
