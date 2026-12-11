//! One DevTools WebSocket: commands out, responses and events back, all on the caller's thread.

mod early;
mod incoming;
mod inline;
mod kept;
mod pipeline;
mod sessions;
mod watching;
mod wire;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::TcpStream;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tungstenite::{Message, WebSocket};

use crate::carried::World;
use crate::failure::{Code, Failure, Result};
use crate::limit::Budget;
use incoming::Incoming;
pub(crate) use incoming::{Outcome, answered, field, text};
pub(crate) use inline::{Answered, Inline, Outbox};
pub(crate) use pipeline::Call;
pub(crate) use watching::Watched;

/// How long a DevTools command may take before it fails.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Events nobody waited for are kept for a later wait, up to this many, besides `Target`
/// events.
const KEPT_EVENTS: usize = 1_000;

/// Whether a call failed because the browser does not know its method, as Chromium without
/// stophium's patches does not know stophium's own.
pub(crate) fn unknown(failure: &Failure) -> bool {
    failure.code == Code::Protocol && failure.message.ends_with("wasn't found")
}

/// A DevTools connection. Every call blocks until its answer arrives; events that arrive
/// meanwhile are queued for [`Connection::wait_for`]. Clones share one WebSocket, which lets a
/// long-lived `batch` or `mcp` keep one connection for all its commands.
#[derive(Clone)]
pub(crate) struct Connection {
    link: Rc<RefCell<Link>>,
}

struct Link {
    socket: WebSocket<TcpStream>,
    next_id: u64,
    events: VecDeque<Event>,
    /// The session this connection attached to each target, by target id, until Chromium
    /// detaches it.
    sessions: HashMap<String, String>,
    /// The isolated world it knows of in each frame's document, oldest first.
    worlds: Vec<World>,
    /// The command this connection works for, while one does.
    budget: Option<Rc<Budget>>,
    /// What handles each message as soon as it is read, for a plain command's dialog guard.
    inline: Option<Box<dyn Inline>>,
    /// Calls sent before the command asks for them.
    early: Vec<early::Early>,
    /// The read timeout the socket has, once one is set.
    armed: Option<Duration>,
    /// Methods this browser does not know, such as stophium's own in another Chromium: a
    /// call to one fails at once.
    unknown: Vec<String>,
    /// The commands sent with [`Outbox::ask`] that Chromium has not answered yet.
    asked: HashSet<u64>,
    /// Chromium's answers to them, for the watch that reads the connection.
    answers: VecDeque<(u64, Outcome)>,
    /// When every wait on it gives up, for one opened with [`Connection::open_by`].
    deadline: Option<Instant>,
}

/// An event Chromium sent, with the session it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Event {
    pub(crate) method: String,
    pub(crate) session: Option<String>,
    pub(crate) params: Value,
}

impl Connection {
    /// Connects to a `ws://` DevTools address, as printed by `stophium serve`, giving up when
    /// the connection or its handshake takes longer than [`COMMAND_TIMEOUT`].
    pub(crate) fn open(ws_url: &str) -> Result<Self> {
        let link = wire::connect(ws_url, Instant::now() + COMMAND_TIMEOUT)?;
        Ok(Self {
            link: Rc::new(RefCell::new(link)),
        })
    }

    /// [`Connection::open`], giving up at `deadline`: the connection, its handshake, and every
    /// call and wait on it after.
    pub(crate) fn open_by(ws_url: &str, deadline: Instant) -> Result<Self> {
        let mut link = wire::connect(ws_url, deadline)?;
        link.deadline = Some(deadline);
        Ok(Self {
            link: Rc::new(RefCell::new(link)),
        })
    }

    /// Sends a command, to a page session or the browser, and returns its result.
    pub(crate) fn call(&mut self, method: &str, params: Value, at: Option<&str>) -> Result<Value> {
        self.call_as(method, params, at)
    }

    /// [`Connection::call`], reading the result straight into `T`. Fields `T` leaves out are
    /// skipped unread, which makes a large reply much cheaper than as a [`Value`].
    pub(crate) fn call_as<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<T> {
        let link = &mut *self.link.borrow_mut();
        if let Some(early) = link.take_early(method, &params, session) {
            return early;
        }
        if link.unknown.iter().any(|unknown| unknown == method) {
            let message = format!("{method}: '{method}' wasn't found");
            return Err(Failure::new(Code::Protocol, message));
        }
        let id = link.send(method, params, session)?;
        let reply = link.reply_as(id, method, COMMAND_TIMEOUT);
        if reply.as_ref().is_err_and(unknown) {
            link.unknown.push(method.to_owned());
        }
        reply
    }

    /// Sends a command without waiting. Its answer is dropped unless [`Connection::reply`]
    /// waits for it next.
    pub(crate) fn send(&mut self, method: &str, params: Value, at: Option<&str>) -> Result<u64> {
        self.link.borrow_mut().send(method, params, at)
    }

    /// The result of the command [`Connection::send`] numbered `id`, or a `timeout` failure
    /// once `limit` passes.
    pub(crate) fn reply(&mut self, id: u64, method: &str, limit: Duration) -> Result<Value> {
        self.link.borrow_mut().reply_as(id, method, limit)
    }

    /// Returns the first event, queued or new, that `wanted` accepts.
    pub(crate) fn wait_for(
        &mut self,
        wanted: impl Fn(&Event) -> bool,
        timeout: Duration,
        what: &str,
    ) -> Result<Event> {
        self.link.borrow_mut().wait_for(wanted, timeout, what)
    }
}

impl Link {
    fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.spoil_early(method, session);
        self.write(method, params, session)
    }

    /// Sends a command, leaving the calls sent early as they are.
    fn write(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        let failed =
            |error: &dyn std::fmt::Display| Failure::new(Code::Connection, error.to_string());
        let text = command(id, method, params, session).map_err(|error| failed(&error))?;
        self.arm_writes(method)?;
        self.socket
            .send(Message::text(text))
            .map_err(|error| failed(&error))?;
        Ok(id)
    }

    fn reply_as<T: DeserializeOwned>(
        &mut self,
        id: u64,
        method: &str,
        limit: Duration,
    ) -> Result<T> {
        let deadline = Instant::now() + limit;
        let outcome = until(|| {
            let incoming = self.next(deadline, method)?;
            Ok(self.answer_to(id, incoming))
        })?;
        let failed = |message: String| Failure::new(Code::Protocol, format!("{method}: {message}"));
        let result = outcome.map_err(failed)?;
        serde_json::from_str(result.get()).map_err(|error| failed(error.to_string()))
    }

    fn wait_for(
        &mut self,
        wanted: impl Fn(&Event) -> bool,
        limit: Duration,
        what: &str,
    ) -> Result<Event> {
        let queued = self.events.iter().position(&wanted);
        if let Some(event) = queued.and_then(|index| self.events.remove(index)) {
            return Ok(event);
        }
        let deadline = Instant::now() + limit;
        until(|| {
            let incoming = self.next(deadline, what)?;
            Ok(self.accept(&wanted, incoming))
        })
    }

    fn answer_to(&mut self, id: u64, incoming: Incoming) -> Option<Outcome> {
        match incoming {
            Incoming::Answer(answered, outcome) if answered == id => Some(outcome),
            Incoming::Event(event) => self.keep(event),
            Incoming::Answer(..) | Incoming::Other => None,
        }
    }

    fn accept(&mut self, wanted: impl Fn(&Event) -> bool, incoming: Incoming) -> Option<Event> {
        match incoming {
            Incoming::Event(event) if wanted(&event) => Some(event),
            Incoming::Event(event) => self.keep(event),
            Incoming::Answer(..) | Incoming::Other => None,
        }
    }

    /// Keeps an event nobody waited for, for a later wait. Past [`KEPT_EVENTS`] the oldest
    /// goes, but never a `Target` event: a watch must see each tab come, go and wait to run.
    /// Gives nothing back to the wait that read it.
    fn keep<T>(&mut self, event: Event) -> Option<T> {
        let lifecycle = |kept: &Event| kept.method.starts_with("Target.");
        if self.events.len() >= KEPT_EVENTS
            && let Some(oldest) = self.events.iter().position(|kept| !lifecycle(kept))
        {
            self.events.remove(oldest);
        }
        self.events.push_back(event);
        None
    }
}

/// A command as Chromium reads it, written straight from its parts.
#[derive(Serialize)]
struct Command<'a> {
    id: u64,
    method: &'a str,
    params: Value,
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    session: Option<&'a str>,
}

/// The text of the command `id`.
fn command(
    id: u64,
    method: &str,
    params: Value,
    session: Option<&str>,
) -> serde_json::Result<String> {
    serde_json::to_string(&Command {
        id,
        method,
        params,
        session,
    })
}

/// Repeats `step` until it yields a value or fails.
fn until<T>(mut step: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    loop {
        if let Some(value) = step()? {
            return Ok(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn a_command_is_written_as_chromium_reads_it() {
        let params = json!({"expression": "1", "returnByValue": true});
        let page = super::command(7, "Runtime.evaluate", params, Some("S1")).unwrap();
        let expected = r#"{"id":7,"method":"Runtime.evaluate","params":{"expression":"1","returnByValue":true},"sessionId":"S1"}"#;
        assert_eq!(page, expected);
        let browser = super::command(8, "Target.getTargets", json!({}), None).unwrap();
        assert_eq!(
            browser,
            r#"{"id":8,"method":"Target.getTargets","params":{}}"#
        );
    }
}
