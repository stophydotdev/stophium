//! Several commands to one session for about the time of one: every command goes before any
//! answer is read. Chromium handles a session's commands in the order they came, and answers
//! may come back in any order.

use std::time::Instant;

use serde_json::Value;

use super::incoming::{Incoming, Outcome};
use super::{COMMAND_TIMEOUT, Connection, Link};
use crate::failure::{Code, Failure, Result};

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
