//! What the guard shares with the commands: the answers planned for the command running now,
//! the tab it acts on, and what the guard found since a command last asked.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use super::{ANSWER_WAIT, Found, Planned};

/// What the guard and the commands share.
#[derive(Default)]
pub(crate) struct Shared {
    state: Mutex<State>,
    /// Signalled each time the guard finishes answering a dialog.
    pub(super) settled: Condvar,
}

#[derive(Default)]
pub(super) struct State {
    /// The answers planned for the confirms and prompts of the command running now, in order.
    pub(super) plan: Vec<Planned>,
    /// How many confirms and prompts took one of them.
    pub(super) taken: usize,
    /// The tab the command acts on, once it chose one. Only its confirms and prompts, and
    /// those of the tabs it opened, take the plan.
    pub(super) acting: Option<String>,
    pub(super) found: Vec<Found>,
    /// Whether the guard is answering a dialog now.
    pub(super) answering: bool,
}

impl State {
    /// The planned answer the next confirm or prompt takes: the next in order, or the last
    /// again once each was taken.
    pub(super) fn take(&mut self) -> Option<Planned> {
        let next = self.plan.get(self.taken).or(self.plan.last()).cloned();
        self.taken += usize::from(next.is_some());
        next
    }
}

impl Shared {
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the guard found since the last call, once a dialog it is answering now is done;
    /// from now on the confirms and prompts take `plan`, once the command picks its tab.
    pub(in crate::cli::dialog) fn swap(&self, plan: Vec<Planned>) -> Vec<Found> {
        let answering = |state: &mut State| state.answering;
        let waited = self
            .settled
            .wait_timeout_while(self.lock(), ANSWER_WAIT, answering);
        let mut state = waited.unwrap_or_else(PoisonError::into_inner).0;
        (state.plan, state.taken, state.acting) = (plan, 0, None);
        std::mem::take(&mut state.found)
    }

    /// From now on the plan answers the confirms and prompts of `tab`, the id of the tab the
    /// command acts on, and of the tabs it opened.
    pub(in crate::cli::dialog) fn act_on(&self, tab: &str) {
        self.lock().acting = Some(tab.to_owned());
    }
}
