//! What a connection keeps for its command: the isolated worlds it knows of.
//!
//! A connection also spends its command's [`Budget`]: its waits stop when the command runs out
//! of time or memory, and with a byte cap it counts what the network delivers to the tabs it
//! attaches, then refuses their requests once the count passes the cap.

use std::rc::Rc;

use serde_json::json;

use super::{Connection, Event, Link};
use crate::carried::World;

/// How many isolated worlds a connection and a session's record keep at most: the newest.
const WORLDS: usize = 16;
use crate::limit::Budget;

impl Connection {
    /// The isolated world known in the frame's document `loader`, reached through the session
    /// on `target`. It is gone with the document.
    pub(crate) fn world(&self, target: &str, frame: &str, loader: &str) -> Option<i64> {
        let worlds = &self.link.borrow().worlds;
        let found = worlds.iter().rev().find(|world| {
            (
                world.target.as_str(),
                world.frame.as_str(),
                world.loader.as_str(),
            ) == (target, frame, loader)
        });
        found.map(|world| world.id)
    }

    /// Keeps `world` in place of any earlier one in its frame, and the newest [`WORLDS`] of all.
    pub(crate) fn keep_world(&mut self, world: World) {
        let worlds = &mut self.link.borrow_mut().worlds;
        worlds.retain(|kept| (&kept.target, &kept.frame) != (&world.target, &world.frame));
        worlds.push(world);
        let over = worlds.len().saturating_sub(WORLDS);
        worlds.drain(..over);
    }

    /// Learns the worlds a session's record kept, in frames it knows no world of.
    pub(crate) fn know_worlds(&mut self, worlds: &[World]) {
        let known = &mut self.link.borrow_mut().worlds;
        let new: Vec<World> = worlds
            .iter()
            .filter(|world| {
                let frame =
                    |kept: &&World| (&kept.target, &kept.frame) == (&world.target, &world.frame);
                !known.iter().any(|kept| frame(&kept))
            })
            .cloned()
            .collect();
        known.splice(0..0, new);
    }

    /// The worlds it knows, oldest first, for a session's record to keep.
    pub(crate) fn worlds(&self) -> Vec<World> {
        self.link.borrow().worlds.clone()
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
