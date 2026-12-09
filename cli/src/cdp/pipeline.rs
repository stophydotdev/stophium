//! Several commands to one session for about the time of one: every command goes before any
//! answer is read. Chromium handles a session's commands in the order they came, so input
//! events keep their order, and answers may come back in any order.

use std::time::Instant;

use serde_json::Value;

use super::incoming::{Incoming, Outcome};
use super::{COMMAND_TIMEOUT, Connection, Link};
use crate::failure::{Code, Failure, Result};

/// How many commands go out before their answers are read: a long text sends thousands of
/// key events, and neither side should hold them all at once.
const WINDOW: usize = 64;

/// A DevTools method and its parameters.
pub(crate) type Call = (&'static str, Value);

impl Connection {
    /// Sends `calls` to the session `at`, or to the browser for `None`, [`WINDOW`] at a time,
    /// and waits for every answer. Fails with the first failure once all of them came.
    pub(crate) fn pipeline(&mut self, calls: Vec<Call>, at: Option<&str>) -> Result<()> {
        let link = &mut *self.link.borrow_mut();
        let (mut calls, mut failed) = (calls.into_iter().peekable(), None);
        while calls.peek().is_some() {
            let sent = send(link, calls.by_ref().take(WINDOW), at)?;
            failed = failed.or(answers(link, sent).err());
        }
        failed.map_or(Ok(()), Err)
    }
}

/// Sends each call without waiting; returns each one's id and method.
fn send(
    link: &mut Link,
    calls: impl Iterator<Item = Call>,
    at: Option<&str>,
) -> Result<Vec<(u64, &'static str)>> {
    let sent = calls.map(|(method, params)| Ok((link.send(method, params, at)?, method)));
    sent.collect()
}

/// Reads until every command in `pending` is answered, keeping the events that come between.
fn answers(link: &mut Link, mut pending: Vec<(u64, &str)>) -> Result<()> {
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let mut failed = None;
    while let Some(&(_, waiting)) = pending.first() {
        match link.next(deadline, waiting)? {
            Incoming::Answer(id, outcome) => {
                failed = failed.or(answered(&mut pending, id, outcome));
            }
            Incoming::Event(event) => {
                link.keep::<()>(event);
            }
            Incoming::Other => (),
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Takes the command `id` off `pending`, with its failure if it failed. An answer to another
/// command, sent earlier without waiting, is dropped.
fn answered(pending: &mut Vec<(u64, &str)>, id: u64, outcome: Outcome) -> Option<Failure> {
    let index = pending.iter().position(|(sent, _)| *sent == id)?;
    let (_, method) = pending.swap_remove(index);
    let failure = |message| Failure::new(Code::Protocol, format!("{method}: {message}"));
    outcome.err().map(failure)
}
