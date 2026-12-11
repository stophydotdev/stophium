//! What a connection does by itself as it reads: a plain command's dialog guard runs on the
//! command's own connection, and some of what Chromium sends cannot wait for the command's
//! next call, as a dialog holds the page that call waits on. The handler only sends; it
//! never waits for an answer, so a read never waits inside another.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::incoming::{Incoming, answered};
use super::{Connection, Event, Link};
use crate::failure::Result;

/// Sends DevTools commands without waiting, and uses sessions Chromium attached by itself.
pub(crate) trait Outbox {
    /// Sends a command without waiting for its answer.
    fn post(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64>;

    /// Sends a command whose answer goes to the handler that sent it, as an inline handler
    /// takes every answer it reads.
    fn ask(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.post(method, params, session)
    }

    /// Uses `session`, which Chromium attached to `target` by itself, for later commands on it.
    fn adopt(&mut self, target: &str, session: &str);
}

/// The answer to a command, as JSON text, or Chromium's error.
pub(crate) type Answered<'a> = std::result::Result<&'a str, &'a str>;

/// Handles what a connection reads as soon as it reads it.
pub(crate) trait Inline {
    /// Handles an event; true when nothing else needs it, which drops it.
    fn event(&mut self, out: &mut dyn Outbox, event: &Event) -> bool;

    /// Takes the answer to a command it posted, as JSON text or Chromium's error, sending what
    /// it needs next without waiting; true when it was one.
    fn answer(&mut self, out: &mut dyn Outbox, id: u64, result: Answered<'_>) -> bool;

    /// Whether it needs the domain `method` turns on to stay on in the tabs.
    fn keeps(&self, method: &str) -> bool;
}

impl Outbox for Link {
    fn post(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.send(method, params, session)
    }

    fn adopt(&mut self, target: &str, session: &str) {
        self.sessions.insert(target.to_owned(), session.to_owned());
    }
}

impl Outbox for Connection {
    fn post(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.send(method, params, session)
    }

    /// Keeps the answer for the watch that reads the connection, whatever read it:
    /// [`Connection::next_event`] hands it back.
    fn ask(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        let link = &mut *self.link.borrow_mut();
        let id = link.send(method, params, session)?;
        link.asked.insert(id);
        Ok(id)
    }

    fn adopt(&mut self, target: &str, session: &str) {
        self.link.borrow_mut().adopt(target, session);
    }
}

impl Connection {
    /// Hands every message read from now on to `inline` first, and the events read before
    /// that no call took.
    pub(crate) fn set_inline(&mut self, mut inline: Box<dyn Inline>) {
        let link = &mut *self.link.borrow_mut();
        let queued = std::mem::take(&mut link.events);
        let kept = queued
            .into_iter()
            .filter(|event| !inline.event(link, event));
        link.events = kept.collect();
        link.inline = Some(inline);
    }

    /// Whether the inline handler needs the domain `method` turns on, such as `Network.enable`,
    /// to stay on in the tabs.
    pub(crate) fn keeps(&self, method: &str) -> bool {
        let link = self.link.borrow();
        link.inline
            .as_ref()
            .is_some_and(|inline| inline.keeps(method))
    }

    /// Stops handing messages to the inline handler.
    pub(crate) fn take_inline(&mut self) -> Option<Box<dyn Inline>> {
        self.link.borrow_mut().inline.take()
    }

    /// Reads what Chromium sends for `limit` at most, until `done`, keeping the events. Fails
    /// once the browser has gone, or the command's budget for `what` runs out.
    pub(crate) fn read_until(
        &mut self,
        limit: Duration,
        what: &str,
        done: impl Fn() -> bool,
    ) -> Result<()> {
        let deadline = Instant::now() + limit;
        while !done() && Instant::now() < deadline {
            let read = self.link.borrow_mut().next(deadline, what);
            match read {
                Ok(incoming) => self.link.borrow_mut().keep_read(incoming),
                Err(_) if Instant::now() >= deadline => break,
                Err(failure) => return Err(failure),
            }
        }
        Ok(())
    }
}

impl Link {
    /// Keeps what was just read, when it is an event, for a later wait.
    pub(super) fn keep_read(&mut self, incoming: Incoming) {
        if let Incoming::Event(event) = incoming {
            self.keep::<()>(event);
        }
    }

    /// Hands what was just read to the inline handler, if there is one: an event or answer it
    /// took comes back as [`Incoming::Other`].
    pub(super) fn inline(&mut self, incoming: Incoming) -> Incoming {
        let Some(mut inline) = self.inline.take() else {
            return incoming;
        };
        let taken = match &incoming {
            Incoming::Event(event) => inline.event(self, event),
            Incoming::Answer(id, outcome) => inline.answer(self, *id, answered(outcome)),
            Incoming::Other => false,
        };
        self.inline = Some(inline);
        if taken { Incoming::Other } else { incoming }
    }
}
