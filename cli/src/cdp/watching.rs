//! Reads for a connection that waits on events rather than answers, as a watch's does: it
//! sleeps until Chromium sends something or another thread wakes it, with no timer.

use std::os::fd::{AsFd, BorrowedFd};
use std::time::Instant;

use rustix::event::{PollFd, PollFlags, poll};

use super::incoming::{Incoming, Outcome};
use super::{Connection, Event, Link};
use crate::failure::{Code, Failure, Result};

/// What a watch's connection hands it next.
pub(crate) enum Watched {
    Event(Event),
    /// The answer to a command sent with [`Outbox::ask`](super::Outbox::ask).
    Answer(u64, Outcome),
    /// The wake socket can be read.
    Woken,
}

impl Connection {
    /// The next event or answer, queued or new, or [`Watched::Woken`] once `wake` can be read.
    /// Waits for one of them; fails once the browser has gone.
    pub(crate) fn next_event(&mut self, wake: BorrowedFd<'_>) -> Result<Watched> {
        next_event(&mut self.link.borrow_mut(), wake)
    }

    /// The next queued answer or event, else the next one read by `deadline`; `None` for
    /// anything else read.
    pub(crate) fn next_by(&mut self, deadline: Instant) -> Result<Option<Watched>> {
        let link = &mut *self.link.borrow_mut();
        if let Some(watched) = queued(link) {
            return Ok(Some(watched));
        }
        Ok(match link.next(deadline, "events")? {
            Incoming::Event(event) => Some(Watched::Event(event)),
            Incoming::Answer(..) | Incoming::Other => None,
        })
    }

    /// Whether the answer to a command sent with [`Outbox::ask`](super::Outbox::ask) is on its
    /// way, or an answer or event was read and not taken yet.
    pub(crate) fn pending(&self) -> bool {
        let link = self.link.borrow();
        !link.asked.is_empty() || !link.answers.is_empty() || !link.events.is_empty()
    }
}

impl Link {
    /// Makes reads wait for data, or return at once when none is there.
    pub(super) fn blocking(&mut self, on: bool) -> Result<()> {
        let socket = self.socket.get_mut();
        socket
            .set_nonblocking(!on)
            .map_err(|error| Failure::new(Code::Connection, error.to_string()))
    }
}

fn next_event(link: &mut Link, wake: BorrowedFd<'_>) -> Result<Watched> {
    loop {
        if let Some(watched) = take_event(link)? {
            return Ok(watched);
        }
        if woken(link, wake)? {
            return Ok(Watched::Woken);
        }
    }
}

/// A queued answer or event, else the next one already read or on the socket, without
/// waiting.
fn take_event(link: &mut Link) -> Result<Option<Watched>> {
    loop {
        if let Some(watched) = queued(link) {
            return Ok(Some(watched));
        }
        link.blocking(false)?;
        let read = link.read();
        link.blocking(true)?;
        match read? {
            Some(Incoming::Event(event)) => return Ok(Some(Watched::Event(event))),
            Some(Incoming::Answer(..) | Incoming::Other) => (),
            None => return Ok(None),
        }
    }
}

/// A queued answer, else a queued event.
fn queued(link: &mut Link) -> Option<Watched> {
    if let Some((id, outcome)) = link.answers.pop_front() {
        return Some(Watched::Answer(id, outcome));
    }
    link.events.pop_front().map(Watched::Event)
}

/// Waits until Chromium sends something or `wake` can be read: true for the second.
fn woken(link: &Link, wake: BorrowedFd<'_>) -> Result<bool> {
    let socket = link.socket.get_ref().as_fd();
    let mut ready = [
        PollFd::new(&socket, PollFlags::IN),
        PollFd::new(&wake, PollFlags::IN),
    ];
    match poll(&mut ready, None) {
        Ok(_) => Ok(!ready[1].revents().is_empty()),
        Err(rustix::io::Errno::INTR) => Ok(false),
        Err(error) => Err(Failure::maybe_ran(Code::Connection, error.to_string())),
    }
}
