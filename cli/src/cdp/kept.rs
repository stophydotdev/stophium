//! What a connection keeps for its command: the isolated worlds it knows of.

use super::Connection;
use crate::carried::World;

/// How many isolated worlds a connection and a session's record keep at most: the newest.
const WORLDS: usize = 16;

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
}
