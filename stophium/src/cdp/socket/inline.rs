//! Some of what Chromium sends cannot wait for the command's next call, as a dialog holds the page
//! that call waits on. The handler only sends; it never waits for an answer, so a read never waits
//! inside another.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::incoming::Incoming;
use super::{Connection, Event, Link};
use crate::failure::Result;

pub(crate) trait Outbox {
    fn post(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64>;

    fn adopt(&mut self, target: &str, session: &str);
}

pub(crate) type Answered<'a> = std::result::Result<&'a str, &'a str>;

pub(crate) trait Inline {
    fn event(&mut self, out: &mut dyn Outbox, event: &Event) -> bool;

    fn answer(&mut self, out: &mut dyn Outbox, id: u64, result: Answered<'_>) -> bool;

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

    fn adopt(&mut self, target: &str, session: &str) {
        self.link.borrow_mut().adopt(target, session);
    }
}

impl Connection {
    pub(crate) fn set_inline(&mut self, mut inline: Box<dyn Inline>) {
        let link = &mut *self.link.borrow_mut();
        let queued = std::mem::take(&mut link.events);
        let kept = queued
            .into_iter()
            .filter(|event| !inline.event(link, event));
        link.events = kept.collect();
        link.inline = Some(inline);
    }

    pub(crate) fn keeps(&self, method: &str) -> bool {
        let link = self.link.borrow();
        link.inline
            .as_ref()
            .is_some_and(|inline| inline.keeps(method))
    }

    pub(crate) fn take_inline(&mut self) -> Option<Box<dyn Inline>> {
        self.link.borrow_mut().inline.take()
    }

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
    pub(super) fn keep_read(&mut self, incoming: Incoming) {
        if let Incoming::Event(event) = incoming {
            self.keep::<()>(event);
        }
    }

    pub(super) fn inline(&mut self, incoming: Incoming) -> Incoming {
        let Some(mut inline) = self.inline.take() else {
            return incoming;
        };
        let taken = match &incoming {
            Incoming::Event(event) => inline.event(self, event),
            Incoming::Answer(id, outcome) => {
                let result = outcome.as_ref().map(|raw| raw.get());
                inline.answer(self, *id, result.map_err(String::as_str))
            }
            Incoming::Other => false,
        };
        self.inline = Some(inline);
        if taken { Incoming::Other } else { incoming }
    }
}
