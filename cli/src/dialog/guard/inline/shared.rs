//! What the connection hands each message to as it reads: the guard.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::{Value, json};

use super::Dialogs;
use crate::cdp::{Answered, Event, Inline, Outbox};
use crate::watch::{self, RUN};

/// The guard, held both by the connection, as it reads, and by the command.
#[derive(Clone)]
pub(super) struct Shared {
    pub(super) dialogs: Rc<RefCell<Dialogs>>,
    /// Set as the guard lets the tabs go: a tab attached from then on is run by hand.
    pub(super) releasing: Rc<Cell<bool>>,
}

impl Shared {
    /// Arms a tab Chromium attached and holds at its start: page events, then lets it run.
    /// The command uses its session too. False for any other attach.
    fn arm_held(&self, out: &mut dyn Outbox, event: &Event) -> bool {
        let held = event.params.get("waitingForDebugger") == Some(&Value::Bool(true));
        let Some(tab) = watch::attached_to(event).filter(|_| held) else {
            return false;
        };
        out.adopt(&tab.id, &tab.session);
        let session = Some(tab.session.as_str());
        let enabled = out.post("Page.enable", json!({}), session);
        let dialogs = &mut self.dialogs.borrow_mut();
        dialogs.tabs.insert(tab.session.clone(), tab.id.clone());
        enabled
            .and_then(|_| out.post(RUN, json!({}), session))
            .is_ok()
    }
}

impl Inline for Shared {
    /// Answers a dialog in one of the guard's tabs, and arms a tab Chromium holds at its start,
    /// as the watch's thread would.
    fn event(&mut self, out: &mut dyn Outbox, event: &Event) -> bool {
        match event.method.as_str() {
            "Page.javascriptDialogOpening" => {
                self.dialogs.borrow_mut().post(out, event);
                true
            }
            "Target.attachedToTarget" if !self.releasing.get() => self.arm_held(out, event),
            _ => false,
        }
    }

    fn answer(&mut self, id: u64, result: Answered<'_>) -> bool {
        let dialogs = &mut *self.dialogs.borrow_mut();
        let Some(answer) = dialogs.answering.remove(&id) else {
            return false;
        };
        dialogs.settle(answer, result.is_ok());
        true
    }
}
