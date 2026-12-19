//! Chromium handles a session's commands in the order they came, so input events keep their order,
//! and answers may come back in any order.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::incoming::{Incoming, Outcome};
use super::{COMMAND_TIMEOUT, Connection, Link};
use crate::failure::{Code, Failure, Result};

const WINDOW: usize = 64;

pub(crate) type Call = (&'static str, Value);

impl Connection {
    pub(crate) fn pipeline(&mut self, calls: Vec<Call>, at: Option<&str>) -> Result<()> {
        self.pipeline_for(calls, at, COMMAND_TIMEOUT)
    }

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

fn send<M: AsRef<str>>(
    link: &mut Link,
    calls: impl Iterator<Item = (M, Value)>,
    at: Option<&str>,
) -> Result<Vec<(u64, M)>> {
    let sent = calls.map(|(method, params)| Ok((link.send(method.as_ref(), params, at)?, method)));
    sent.collect()
}

impl Connection {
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
}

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
