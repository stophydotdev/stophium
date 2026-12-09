//! A connection kept from one command to the next, as `batch` and `mcp` keep theirs. Before
//! each command it drops what Chromium sent since the last one; after each, it detaches the
//! sessions the command attached, so the page runs between commands as it does between plain
//! commands. A session holds what its commands turned on: the accessibility tree, which the
//! page keeps up to date while any session holds it and `Accessibility.disable` leaves alone
//! unless `Accessibility.enable` turned it on; the DOM agent; and every remote object.
//!
//! A connection also spends its command's [`Budget`]: its waits stop when the command runs out
//! of time or memory, and with a byte cap it counts what the network delivers to the tabs it
//! attaches, then refuses their requests once the count passes the cap.

use std::rc::Rc;

use serde_json::json;

use super::{Connection, Event, Link};
use crate::failure::{Code, Failure, Result};
use crate::limit::Budget;

impl Connection {
    /// The isolated world this connection made last in the frame, reached through the session
    /// on `target`. It is gone with the frame's document.
    pub(crate) fn world(&self, target: &str, frame: &str) -> Option<i64> {
        let key = (target.to_owned(), frame.to_owned());
        self.link.borrow().worlds.get(&key).copied()
    }

    pub(crate) fn keep_world(&mut self, target: &str, frame: &str, world: i64) {
        let worlds = &mut self.link.borrow_mut().worlds;
        worlds.insert((target.to_owned(), frame.to_owned()), world);
    }

    /// Reads and drops what Chromium sent before now, so a command on a kept connection sees
    /// only what happens once it starts, as on a new one. Fails once the browser has gone.
    pub(crate) fn drain(&mut self) -> Result<()> {
        let link = &mut *self.link.borrow_mut();
        let blocking = |held: &mut Link, on: bool| {
            let socket = held.socket.get_mut();
            socket
                .set_nonblocking(!on)
                .map_err(|error| Failure::new(Code::Connection, error.to_string()))
        };
        blocking(link, false)?;
        let failed = std::iter::from_fn(|| link.read().transpose()).find_map(Result::err);
        blocking(link, true)?;
        link.events.clear();
        failed.map_or(Ok(()), Err)
    }

    /// Detaches every session this connection attached, without waiting:
    /// [`Connection::drain`] drops the answers. Isolated worlds outlive their session, so the
    /// next command still finds them.
    pub(crate) fn detach_all(&mut self) {
        let link = &mut *self.link.borrow_mut();
        for (_, session) in std::mem::take(&mut link.sessions) {
            let detach = json!({"sessionId": session});
            link.send("Target.detachFromTarget", detach, None).ok();
        }
    }

    /// Spends `budget` from now on, in place of any budget it spent before.
    pub(crate) fn spend(&mut self, budget: Rc<Budget>) {
        self.link.borrow_mut().budget = Some(budget);
    }

    /// Whether a byte cap counts this connection's network events, which then must stay on.
    pub(crate) fn metering(&self) -> bool {
        self.link.borrow().capped().is_some()
    }
}

impl Link {
    fn capped(&self) -> Option<&Budget> {
        self.budget
            .as_deref()
            .filter(|budget| budget.bytes().is_some())
    }

    /// Under a byte cap, counts a network event against the budget and drops it, except
    /// `Network.responseReceived`, which a navigation reads for the challenge check. The event
    /// that takes the count past the cap blocks every later request of each tab the connection
    /// attached, and stops their loads, which ends downloads already running. Without a byte
    /// cap the event is left for whoever enabled `Network`, such as the network recorder.
    pub(super) fn metered(&mut self, event: &Event) -> bool {
        let network = event.method.starts_with("Network.");
        let Some(over) = self
            .capped()
            .filter(|_| network)
            .map(|cap| cap.count(event))
        else {
            return false;
        };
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
