//! Calls sent early, before the command asks for them, so their round trip overlaps one it
//! waits for anyway: the tab list and each tab's frame tree go out as the dialog guard
//! attaches. The command's first matching call takes the answer instead of sending again. An
//! early answer holds only until anything else that could change it goes to its session.

use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::Value;

use super::incoming::{Incoming, Outcome};
use super::{COMMAND_TIMEOUT, Connection, Link};
use crate::failure::{Code, Failure, Result};

/// Calls that change nothing an early answer says, so they leave it standing.
const HARMLESS: &[&str] = &[
    "Page.enable",
    "Page.setInterceptFileChooserDialog",
    "Runtime.runIfWaitingForDebugger",
    "Target.attachToTarget",
    "Target.setAutoAttach",
];

/// A call sent early, and its answer once it came.
pub(super) struct Early {
    method: String,
    params: Value,
    session: Option<String>,
    id: u64,
    outcome: Option<Outcome>,
}

impl Connection {
    /// Sends a call now that the command makes later, to the session `at` or the browser.
    pub(crate) fn early(&mut self, method: &str, params: Value, at: Option<&str>) -> Result<u64> {
        let link = &mut *self.link.borrow_mut();
        let id = link.write(method, params.clone(), at)?;
        link.early.push(Early {
            method: method.to_owned(),
            params,
            session: at.map(str::to_owned),
            id,
            outcome: None,
        });
        Ok(id)
    }

    /// Waits up to `limit` for the answer to the early call `id`, leaving it for the command.
    pub(crate) fn answered_early(&mut self, id: u64, limit: Duration) -> Result<()> {
        let deadline = Instant::now() + limit;
        let link = &mut *self.link.borrow_mut();
        link.await_early(id, deadline, "an early answer").map(drop)
    }
}

impl Link {
    /// The answer to a call already sent early with the same method and parameters to the
    /// same session, waiting for it if need be; `None` when there is none.
    pub(super) fn take_early<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: &Value,
        session: Option<&str>,
    ) -> Option<Result<T>> {
        let same = |early: &Early| {
            (
                early.method.as_str(),
                &early.params,
                early.session.as_deref(),
            ) == (method, params, session)
        };
        let id = self.early.iter().find(|early| same(early))?.id;
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        if let Err(failure) = self.await_early(id, deadline, method) {
            return Some(Err(failure));
        }
        let index = self.early.iter().position(|early| early.id == id)?;
        let outcome = self.early.remove(index).outcome?;
        let failed = |message: String| Failure::new(Code::Protocol, format!("{method}: {message}"));
        let parsed =
            outcome.and_then(|raw| serde_json::from_str(raw.get()).map_err(|e| e.to_string()));
        Some(parsed.map_err(failed))
    }

    /// Reads until the early call `id` is answered, or dropped, keeping the events; whether
    /// its answer waits for the command.
    fn await_early(&mut self, id: u64, deadline: Instant, what: &str) -> Result<bool> {
        let open = |early: &Early| early.id == id && early.outcome.is_none();
        while self.early.iter().any(open) {
            let incoming = self.next(deadline, what)?;
            self.keep_read(incoming);
        }
        Ok(self.early.iter().any(|early| early.id == id))
    }

    /// Drops the early calls to `session` that `method` could change the answer to.
    pub(super) fn spoil_early(&mut self, method: &str, session: Option<&str>) {
        if !HARMLESS.contains(&method) {
            self.early
                .retain(|early| early.session.as_deref() != session);
        }
    }

    /// Keeps the answer to an early call; [`Incoming::Other`] in place of it.
    pub(super) fn keep_early(&mut self, incoming: Incoming) -> Incoming {
        if let Incoming::Answer(id, outcome) = incoming {
            match self.early.iter_mut().find(|early| early.id == id) {
                Some(early) => early.outcome = Some(outcome),
                None => return Incoming::Answer(id, outcome),
            }
            return Incoming::Other;
        }
        incoming
    }

    /// Drops the early calls to a session that is gone.
    pub(super) fn forget_early(&mut self, session: Option<&str>) {
        self.early
            .retain(|early| early.session.as_deref() != session);
    }
}
