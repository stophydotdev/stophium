use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use super::{ANSWER_WAIT, Found, Planned};

#[derive(Default)]
pub(crate) struct Shared {
    state: Mutex<State>,
    pub(super) settled: Condvar,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) plan: Vec<Planned>,
    pub(super) taken: usize,
    pub(super) acting: Option<String>,
    pub(super) found: Vec<Found>,
    pub(super) answering: bool,
}

impl State {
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

    pub(in crate::cli::dialog) fn swap(&self, plan: Vec<Planned>) -> Vec<Found> {
        let answering = |state: &mut State| state.answering;
        let waited = self
            .settled
            .wait_timeout_while(self.lock(), ANSWER_WAIT, answering);
        let mut state = waited.unwrap_or_else(PoisonError::into_inner).0;
        (state.plan, state.taken, state.acting) = (plan, 0, None);
        std::mem::take(&mut state.found)
    }

    pub(in crate::cli::dialog) fn act_on(&self, tab: &str) {
        self.lock().acting = Some(tab.to_owned());
    }
}
