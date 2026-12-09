//! Answering one dialog the guard saw.

use serde_json::{Value, json};

use super::Dialogs;
use crate::cdp::{Connection, Event};
use crate::dialog::{Answered, Found, Seen};

impl Dialogs {
    /// Accepts `alert` and `beforeunload`; answers `confirm` and `prompt` with the plan, once,
    /// or dismisses them. When Chromium refuses the answer, as when another client answered
    /// first, the plan is kept for the next dialog. A command asking what the guard answered
    /// waits while it answers, so a dialog that held the command is listed with it.
    pub(super) fn answer(&mut self, connection: &mut Connection, event: &Event) {
        let Some((session, tab)) = event
            .session
            .as_deref()
            .and_then(|session| Some((session, self.tabs.get(session)?.clone())))
        else {
            return;
        };
        let text = |name: &str| {
            let value = event.params.get(name).and_then(Value::as_str);
            value.unwrap_or_default().to_owned()
        };
        let kind = text("type");
        let planned = {
            let mut state = self.shared.lock();
            state.answering = true;
            let takes_plan = matches!(kind.as_str(), "confirm" | "prompt");
            takes_plan.then(|| state.plan.take()).flatten()
        };
        let accepted = planned.as_ref().map_or(
            matches!(kind.as_str(), "alert" | "beforeunload"),
            |chosen| chosen.accept,
        );
        let typed = planned
            .as_ref()
            .and_then(|chosen| chosen.text.clone())
            .unwrap_or_else(|| text("defaultPrompt"));
        let reply = json!({"accept": accepted, "promptText": typed});
        let handled = connection
            .call("Page.handleJavaScriptDialog", reply, Some(session))
            .is_ok();
        let mut state = self.shared.lock();
        state.answering = false;
        if handled {
            let message = text("message");
            let seen = Seen {
                kind,
                message,
                accepted,
                planned,
            };
            state.answered.push(Answered {
                tab,
                found: Found::Dialog(seen),
            });
        } else {
            state.plan = planned.or_else(|| state.plan.take());
        }
        self.shared.settled.notify_all();
    }
}
