//! The pool's reaper: the thread that closes retired browsers.

use super::state::{self, Browser, Running};
use super::{Guard, Shared};
use crate::session::{Record, Store};

/// Retires browsers idle for longer than the pool allows and closes retired ones once their
/// last job ends, until the pool drops; then closes every browser.
pub(super) fn reap(shared: &Shared) {
    let mut state = shared.state();
    while !state.closing {
        let closing = state.retire_idle(shared.idle);
        state = if closing.is_empty() {
            let next = state.next_idle(shared.idle);
            shared.wait(state, next)
        } else {
            drop(state);
            close_all(shared, closing)
        };
    }
    let all = (state.browsers.iter_mut())
        .filter_map(Browser::take)
        .collect();
    drop(state);
    drop(close_all(shared, all));
}

/// Closes each browser, by its id and what runs it, then forgets them.
fn close_all(shared: &Shared, closing: Vec<(u64, Running)>) -> Guard<'_> {
    for (id, running) in closing {
        close(&shared.store, id, running);
    }
    let mut state = shared.state();
    state.forget_closed();
    shared.changed.notify_all();
    state
}

/// Closes the browser `id`: stops its Chromium, which gets a grace period before it is
/// killed and reaped, then its watch and its context openers, which fail once it is gone, and
/// only then removes its session's files, so no opener writes after.
pub(super) fn close(store: &Store, id: u64, running: Running) {
    let Running {
        chromium,
        watch,
        late,
        ..
    } = running;
    drop(chromium);
    watch.stop();
    for opener in late {
        opener.join().ok();
    }
    store.forget(&state::session(id), &Record::default()).ok();
}
