//! Stopping retired browsers on one thread of their own: stopping one waits for its processes
//! to exit and removes its profile, seconds a read must not spend holding its slot.

use std::sync::LazyLock;
use std::sync::mpsc::{self, Sender};
use std::thread;

use crate::browser::launch;

/// The reaper's queue, or `None` when no thread could start for it.
static REAPER: LazyLock<Option<Sender<launch::Browser>>> = LazyLock::new(|| {
    let (send, receive) = mpsc::channel::<launch::Browser>();
    let reaping = thread::Builder::new()
        .name("stophium-reaper".to_owned())
        .spawn(move || receive.into_iter().for_each(drop));
    reaping.ok().map(|_| send)
});

/// Stops `browser` on the reaper's thread, or here when it has none.
pub(crate) fn reap(browser: launch::Browser) {
    let left = match REAPER.as_ref() {
        Some(reaper) => reaper.send(browser).err().map(|unsent| unsent.0),
        None => Some(browser),
    };
    drop(left);
}
