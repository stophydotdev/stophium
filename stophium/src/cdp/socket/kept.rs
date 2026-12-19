//! A session holds what its commands turned on: the accessibility tree, which the
//! page keeps up to date while any session holds it and `Accessibility.disable` leaves alone
//! unless `Accessibility.enable` turned it on; the DOM agent; and every remote object.

use std::rc::Rc;

use serde_json::json;

use super::{Connection, Event, Link};
use serde::{Deserialize, Serialize};

use crate::failure::Result;

const WORLDS: usize = 16;
use crate::browser::limit::Budget;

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

    pub(crate) fn keep_world(&mut self, world: World) {
        let worlds = &mut self.link.borrow_mut().worlds;
        worlds.retain(|kept| (&kept.target, &kept.frame) != (&world.target, &world.frame));
        worlds.push(world);
        let over = worlds.len().saturating_sub(WORLDS);
        worlds.drain(..over);
    }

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

    pub(crate) fn worlds(&self) -> Vec<World> {
        self.link.borrow().worlds.clone()
    }

    pub(crate) fn drain(&mut self) -> Result<()> {
        let link = &mut *self.link.borrow_mut();
        link.blocking(false)?;
        let failed = std::iter::from_fn(|| link.read().transpose()).find_map(Result::err);
        link.blocking(true)?;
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

    pub(crate) fn spend(&mut self, budget: Rc<Budget>) {
        self.link.borrow_mut().budget = Some(budget);
    }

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

/// Context ids count up in each renderer process, so once the frame moves to another process the
/// same id can name another world, even the page's own; a document never moves, so its loader id
/// rules that out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct World {
    pub(crate) target: String,
    pub(crate) frame: String,
    pub(crate) loader: String,
    pub(crate) id: i64,
}
