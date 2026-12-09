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
    /// Counts a network event against the budget and drops it: no command waits for one.
    /// The event that takes the count past the cap blocks every later request of each tab the
    /// connection attached, and stops their loads, which ends downloads already running.
    pub(super) fn metered(&mut self, event: &Event) -> bool {
        if !event.method.starts_with("Network.") {
            return false;
        }
        let over = self
            .budget
            .as_ref()
            .is_some_and(|budget| budget.count(event));
        let sessions: Vec<String> = self.sessions.values().filter(|_| over).cloned().collect();
        for session in sessions {
            let block = json!({"urls": ["*"]});
            self.send("Network.setBlockedURLs", block, Some(&session))
                .ok();
            self.send("Page.stopLoading", json!({}), Some(&session))
                .ok();
        }
        true
    }
}
