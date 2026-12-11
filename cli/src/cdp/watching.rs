//! Reads for a connection that waits on events rather than answers, as a watch's does: it
//! sleeps until Chromium sends something or another thread wakes it, with no timer.

use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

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

    /// The events Chromium sends before it answers the command [`Connection::send`] numbered
    /// `id`, read for `limit` at most. A browser-wide command answers after every event Chromium
    /// sent before it, so this reads exactly what was on its way when the command went.
    pub(crate) fn events_before(&mut self, id: u64, limit: Duration) -> Vec<Event> {
        let link = &mut *self.link.borrow_mut();
        let deadline = Instant::now() + limit;
        let mut events = Vec::new();
        while let Ok(incoming) = link.next(deadline, "events") {
            match incoming {
                Incoming::Answer(answered, _) if answered == id => break,
                Incoming::Event(event) => events.push(event),
                Incoming::Answer(..) | Incoming::Other => (),
            }
        }
        events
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
        if let Some((id, outcome)) = link.answers.pop_front() {
            return Ok(Some(Watched::Answer(id, outcome)));
        }
        if let Some(event) = link.events.pop_front() {
            return Ok(Some(Watched::Event(event)));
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
