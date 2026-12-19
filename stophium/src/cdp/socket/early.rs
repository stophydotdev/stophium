use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::Value;

use super::incoming::{Incoming, Outcome};
use super::{COMMAND_TIMEOUT, Connection, Link};
use crate::failure::{Code, Failure, Result};

const HARMLESS: &[&str] = &[
    "Page.enable",
    "Page.setInterceptFileChooserDialog",
    "Runtime.runIfWaitingForDebugger",
    "Target.attachToTarget",
    "Target.setAutoAttach",
];

pub(super) struct Early {
    method: String,
    params: Value,
    session: Option<String>,
    id: u64,
    outcome: Option<Outcome>,
}

impl Connection {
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

    pub(crate) fn answered_early(&mut self, id: u64, limit: Duration) -> Result<()> {
        let deadline = Instant::now() + limit;
        let link = &mut *self.link.borrow_mut();
        link.await_early(id, deadline, "an early answer").map(drop)
    }
}

impl Link {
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

    fn await_early(&mut self, id: u64, deadline: Instant, what: &str) -> Result<bool> {
        let open = |early: &Early| early.id == id && early.outcome.is_none();
        while self.early.iter().any(open) {
            let incoming = self.next(deadline, what)?;
            self.keep_read(incoming);
        }
        Ok(self.early.iter().any(|early| early.id == id))
    }

    pub(super) fn spoil_early(&mut self, method: &str, session: Option<&str>) {
        if !HARMLESS.contains(&method) {
            self.early
                .retain(|early| early.session.as_deref() != session);
        }
    }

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

    pub(super) fn forget_early(&mut self, session: Option<&str>) {
        self.early
            .retain(|early| early.session.as_deref() != session);
    }
}
