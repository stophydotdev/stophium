//! Several commands to one session for about the time of one: every command goes before any
//! answer is read. Chromium handles a session's commands in the order they came, so input
//! events keep their order, and answers may come back in any order.

use std::time::{Duration, Instant};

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
        self.pipeline_for(calls, at, COMMAND_TIMEOUT)
    }

    /// [`Connection::pipeline`], failing with `timeout` once the answers to a window of calls
    /// take longer than `limit`.
    pub(crate) fn pipeline_for<M: AsRef<str>>(
        &mut self,
        calls: Vec<(M, Value)>,
        at: Option<&str>,
        limit: Duration,
    ) -> Result<()> {
        let link = &mut *self.link.borrow_mut();
        let (mut calls, mut failed) = (calls.into_iter().peekable(), None);
        while calls.peek().is_some() {
            let sent = send(link, calls.by_ref().take(WINDOW), at)?;
            failed = failed.or(answers(link, sent, limit).err());
        }
        failed.map_or(Ok(()), Err)
    }
}

/// Sends each call without waiting; returns each one's id and method.
fn send<M: AsRef<str>>(
    link: &mut Link,
    calls: impl Iterator<Item = (M, Value)>,
    at: Option<&str>,
) -> Result<Vec<(u64, M)>> {
    let sent = calls.map(|(method, params)| Ok((link.send(method.as_ref(), params, at)?, method)));
    sent.collect()
}

impl Connection {
    /// Sends `calls` to the session `at` together and returns each one's result, in their
    /// order, once every answer came.
    pub(crate) fn together<const N: usize>(
        &mut self,
        calls: [(&str, Value); N],
        at: Option<&str>,
    ) -> Result<[Result<Value>; N]> {
        let link = &mut *self.link.borrow_mut();
        let mut sent = [(0, ""); N];
        for (slot, (method, params)) in sent.iter_mut().zip(calls) {
            *slot = (link.send(method, params, at)?, method);
        }
        let mut results = std::array::from_fn(|_| None);
        collect(link, &sent, &mut results)?;
        Ok(results.map(|result| result.unwrap_or(Ok(Value::Null))))
    }

    /// [`Connection::together`] for a number of calls known only when it runs, [`WINDOW`] at a
    /// time.
    pub(crate) fn all_together(
        &mut self,
        calls: Vec<Call>,
        at: Option<&str>,
    ) -> Result<Vec<Result<Value>>> {
        let link = &mut *self.link.borrow_mut();
        let (mut calls, mut results) = (calls.into_iter().peekable(), Vec::new());
        while calls.peek().is_some() {
            let sent = calls.by_ref().take(WINDOW);
            let sent = sent.map(|(method, params)| Ok((link.send(method, params, at)?, method)));
            let sent: Vec<_> = sent.collect::<Result<_>>()?;
            let mut window: Vec<_> = std::iter::repeat_with(|| None).take(sent.len()).collect();
            collect(link, &sent, &mut window)?;
            results.extend(
                window
                    .into_iter()
                    .map(|result| result.unwrap_or(Ok(Value::Null))),
            );
        }
        Ok(results)
    }
}

/// Reads until each command in `sent` has its result in `results`, keeping the events between.
fn collect(
    link: &mut Link,
    sent: &[(u64, &str)],
    results: &mut [Option<Result<Value>>],
) -> Result<()> {
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    while let Some(index) = results.iter().position(Option::is_none) {
        let waiting = sent.get(index).map_or("", |(_, method)| method);
        match link.next(deadline, waiting)? {
            Incoming::Answer(id, outcome) => settle(sent, results, id, outcome),
            Incoming::Event(event) => {
                link.keep::<()>(event);
            }
            Incoming::Other => (),
        }
    }
    Ok(())
}

/// Puts the answer to the command `id`, as JSON or its failure, in its place in `results`.
fn settle(sent: &[(u64, &str)], results: &mut [Option<Result<Value>>], id: u64, outcome: Outcome) {
    let Some(index) = sent.iter().position(|(sent, _)| *sent == id) else {
        return;
    };
    let method = sent.get(index).map_or("", |(_, method)| method);
    let failed = |message: String| Failure::new(Code::Protocol, format!("{method}: {message}"));
    let value = outcome.and_then(|raw| serde_json::from_str(raw.get()).map_err(|e| e.to_string()));
    if let Some(slot) = results.get_mut(index) {
        *slot = Some(value.map_err(failed));
    }
}

/// Reads until every command in `pending` is answered, keeping the events that come between.
fn answers<M: AsRef<str>>(
    link: &mut Link,
    mut pending: Vec<(u64, M)>,
    limit: Duration,
) -> Result<()> {
    let deadline = Instant::now() + limit;
    let mut failed = None;
    while let Some((_, waiting)) = pending.first() {
        match link.next(deadline, waiting.as_ref())? {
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
fn answered<M: AsRef<str>>(
    pending: &mut Vec<(u64, M)>,
    id: u64,
    outcome: Outcome,
) -> Option<Failure> {
    let index = pending.iter().position(|(sent, _)| *sent == id)?;
    let (_, method) = pending.swap_remove(index);
    let failure = |message| {
        let method = method.as_ref();
        Failure::new(Code::Protocol, format!("{method}: {message}"))
    };
    outcome.err().map(failure)
}
