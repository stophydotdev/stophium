//! A connection that spends a command's [`Budget`]: its waits stop when the command runs out of
//! time or memory, and with a byte cap it counts what the network delivers to the tabs it
//! attaches, then refuses their requests once the count passes the cap.

use std::rc::Rc;

use serde_json::json;

use super::{Connection, Event, Link};
use crate::failure::Result;
use crate::limit::Budget;

impl Connection {
    /// Spends `budget` from now on, in place of any budget it spent before.
    pub(crate) fn spend(&mut self, budget: Rc<Budget>) {
        self.link.borrow_mut().budget = Some(budget);
    }

    /// Whether a byte cap counts this connection's network events, which then must stay on.
    pub(crate) fn metering(&self) -> bool {
        self.link
            .borrow()
            .budget
            .as_ref()
            .is_some_and(|budget| budget.bytes().is_some())
    }

    /// Turns on the network events a byte cap counts, on a session this connection just
    /// attached. `Network.enable` changes nothing a page can observe.
    pub(super) fn meter(&mut self, session: &str) -> Result<()> {
        let metered = self
            .link
            .borrow()
            .budget
            .as_ref()
            .and_then(|budget| budget.bytes());
        if metered.is_some() {
            self.call("Network.enable", json!({}), Some(session))?;
        }
        Ok(())
    }
}

impl Link {
    /// Under a byte cap, counts a network event against the budget and drops it, except
    /// `Network.responseReceived`, which a navigation reads for the challenge check. The event that takes the count past the cap blocks every later request
    /// of each tab the connection attached, and stops their loads, which ends downloads
    /// already running. Without a byte cap the event is left for whoever enabled `Network`,
    /// such as the network recorder.
    pub(super) fn metered(&mut self, event: &Event) -> bool {
        let Some(budget) = self
            .budget
            .as_ref()
            .filter(|budget| budget.bytes().is_some())
        else {
            return false;
        };
        if !event.method.starts_with("Network.") {
            return false;
        }
        let over = budget.count(event);
        let sessions: Vec<String> = self.sessions.values().filter(|_| over).cloned().collect();
        for session in sessions {
            let block = json!({"urls": ["*"]});
            self.send("Network.setBlockedURLs", block, Some(&session))
                .ok();
            self.send("Page.stopLoading", json!({}), Some(&session))
                .ok();
        }
        event.method != "Network.responseReceived"
    }
}
