mod early;
mod incoming;
mod inline;
mod kept;
mod pipeline;
mod sessions;
mod watching;
mod wire;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::net::TcpStream;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use crate::browser::limit::Budget;
use crate::failure::{Code, Failure, Result};
use incoming::{Incoming, Outcome};
pub(crate) use incoming::{field, text};
pub(crate) use inline::{Answered, Inline, Outbox};
pub(crate) use kept::World;
pub(crate) use pipeline::Call;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

const KEPT_EVENTS: usize = 1_000;

/// Whether a call failed because the browser does not know its method, as Chromium without
/// stophium's patches does not know stophium's own.
pub(crate) fn unknown(failure: &Failure) -> bool {
    failure.code == Code::Protocol && failure.message.ends_with("wasn't found")
}

#[derive(Clone)]
pub(crate) struct Connection {
    link: Rc<RefCell<Link>>,
}

struct Link {
    socket: WebSocket<TcpStream>,
    next_id: u64,
    events: VecDeque<Event>,
    sessions: HashMap<String, String>,
    worlds: Vec<World>,
    budget: Option<Rc<Budget>>,
    inline: Option<Box<dyn Inline>>,
    early: Vec<early::Early>,
    armed: Option<Duration>,
    unknown: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Event {
    pub(crate) method: String,
    pub(crate) session: Option<String>,
    pub(crate) params: Value,
}

impl Connection {
    pub(crate) fn open(ws_url: &str) -> Result<Self> {
        let failed = |at: &str, error: &dyn std::fmt::Display| {
            Failure::new(Code::Connection, format!("{at}: {error}"))
        };
        let host = ws_url
            .strip_prefix("ws://")
            .and_then(|rest| rest.split('/').next());
        let host = host.ok_or_else(|| failed(ws_url, &"expected a ws:// address"))?;
        let stream = TcpStream::connect(host).map_err(|error| failed(host, &error))?;
        stream.set_nodelay(true).ok();
        let config = WebSocketConfig::default()
            .max_message_size(None)
            .max_frame_size(None);
        let (socket, _) = tungstenite::client::client_with_config(ws_url, stream, Some(config))
            .map_err(|error| failed(ws_url, &error))?;
        let link = Link {
            socket,
            next_id: 0,
            events: VecDeque::new(),
            sessions: HashMap::new(),
            worlds: Vec::new(),
            budget: None,
            inline: None,
            early: Vec::new(),
            armed: None,
            unknown: Vec::new(),
        };
        Ok(Self {
            link: Rc::new(RefCell::new(link)),
        })
    }

    pub(crate) fn call(&mut self, method: &str, params: Value, at: Option<&str>) -> Result<Value> {
        self.call_as(method, params, at)
    }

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

    pub(crate) fn send(&mut self, method: &str, params: Value, at: Option<&str>) -> Result<u64> {
        self.link.borrow_mut().send(method, params, at)
    }

    pub(crate) fn reply(&mut self, id: u64, method: &str, limit: Duration) -> Result<Value> {
        self.link.borrow_mut().reply_as(id, method, limit)
    }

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

    fn write(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        let failed =
            |error: &dyn std::fmt::Display| Failure::new(Code::Connection, error.to_string());
        let text = command(id, method, params, session).map_err(|error| failed(&error))?;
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

    fn keep<T>(&mut self, event: Event) -> Option<T> {
        if self.events.len() == KEPT_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
        None
    }
}

#[derive(Serialize)]
struct Command<'a> {
    id: u64,
    method: &'a str,
    params: Value,
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    session: Option<&'a str>,
}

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
