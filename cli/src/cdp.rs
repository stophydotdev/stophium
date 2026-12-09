//! One DevTools WebSocket: commands out, responses and events back, all on the caller's thread.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Map, Value};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use crate::failure::{Code, Failure, Result};

/// How long a DevTools command may take before it fails.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Events nobody waited for are kept for a later wait, up to this many.
const KEPT_EVENTS: usize = 1_000;

/// An event Chromium sent, with the session it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Event {
    pub(crate) method: String,
    pub(crate) session: Option<String>,
    pub(crate) params: Value,
}

/// A DevTools connection. Every call blocks until its answer arrives; events that arrive
/// meanwhile are queued for [`Connection::wait_for`].
pub(crate) struct Connection {
    socket: WebSocket<TcpStream>,
    next_id: u64,
    events: VecDeque<Event>,
}

impl Connection {
    /// Connects to a `ws://` DevTools address, as printed by `stophium serve`.
    pub(crate) fn open(ws_url: &str) -> Result<Self> {
        let host = ws_url
            .strip_prefix("ws://")
            .and_then(|rest| rest.split('/').next())
            .ok_or_else(|| {
                Failure::new(
                    Code::Connection,
                    format!("{ws_url}: expected a ws:// address"),
                )
            })?;
        let stream = TcpStream::connect(host)
            .map_err(|error| Failure::new(Code::Connection, format!("{host}: {error}")))?;
        stream.set_nodelay(true).ok();
        let config = WebSocketConfig::default()
            .max_message_size(None)
            .max_frame_size(None);
        let (socket, _) = tungstenite::client::client_with_config(ws_url, stream, Some(config))
            .map_err(|error| Failure::new(Code::Connection, format!("{ws_url}: {error}")))?;
        Ok(Self {
            socket,
            next_id: 0,
            events: VecDeque::new(),
        })
    }

    /// Sends a command, to a page session or the browser, and returns its result.
    pub(crate) fn call(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value> {
        let id = self.send(method, params, session)?;
        self.reply(id, method, COMMAND_TIMEOUT)
    }

    /// Sends a command without waiting. Its answer is dropped unless [`Connection::reply`]
    /// waits for it next.
    pub(crate) fn send(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        let mut command = Map::new();
        command.insert("id".to_owned(), id.into());
        command.insert("method".to_owned(), method.into());
        command.insert("params".to_owned(), params);
        if let Some(session) = session {
            command.insert("sessionId".to_owned(), session.into());
        }
        self.socket
            .send(Message::text(Value::Object(command).to_string()))
            .map_err(|error| Failure::new(Code::Connection, error.to_string()))?;
        Ok(id)
    }

    /// The result of the command [`Connection::send`] numbered `id`, or a `timeout` failure
    /// once `limit` passes.
    pub(crate) fn reply(&mut self, id: u64, method: &str, limit: Duration) -> Result<Value> {
        let deadline = Instant::now() + limit;
        let outcome = until(|| {
            let incoming = self.next(deadline, method)?;
            Ok(self.answer_to(id, incoming))
        })?;
        outcome.map_err(|message| Failure::new(Code::Protocol, format!("{method}: {message}")))
    }

    /// Returns the first event, queued or new, that `wanted` accepts.
    pub(crate) fn wait_for(
        &mut self,
        wanted: impl Fn(&Event) -> bool,
        timeout: Duration,
        what: &str,
    ) -> Result<Event> {
        if let Some(event) = self
            .events
            .iter()
            .position(&wanted)
            .and_then(|index| self.events.remove(index))
        {
            return Ok(event);
        }
        let deadline = Instant::now() + timeout;
        until(|| {
            let incoming = self.next(deadline, what)?;
            Ok(self.accept(&wanted, incoming))
        })
    }

    fn answer_to(
        &mut self,
        id: u64,
        incoming: Incoming,
    ) -> Option<std::result::Result<Value, String>> {
        match incoming {
            Incoming::Response {
                id: answered,
                outcome,
            } if answered == id => Some(outcome),
            Incoming::Event(event) => {
                self.keep(event);
                None
            }
            Incoming::Response { .. } | Incoming::Other => None,
        }
    }

    fn accept(&mut self, wanted: impl Fn(&Event) -> bool, incoming: Incoming) -> Option<Event> {
        match incoming {
            Incoming::Event(event) if wanted(&event) => Some(event),
            Incoming::Event(event) => {
                self.keep(event);
                None
            }
            Incoming::Response { .. } | Incoming::Other => None,
        }
    }

    fn keep(&mut self, event: Event) {
        if self.events.len() == KEPT_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    fn next(&mut self, deadline: Instant, what: &str) -> Result<Incoming> {
        until(|| {
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
                .ok_or_else(|| Failure::maybe_ran(Code::Timeout, what))?;
            self.read(left)
        })
    }

    /// One read from the socket. `None` when it waited `left` without a message, or got a
    /// control frame.
    fn read(&mut self, left: Duration) -> Result<Option<Incoming>> {
        self.socket
            .get_mut()
            .set_read_timeout(Some(left))
            .map_err(|error| Failure::maybe_ran(Code::Connection, error.to_string()))?;
        match self.socket.read() {
            Ok(Message::Text(text)) => Ok(Some(Incoming::parse(&text))),
            Ok(Message::Close(_)) => Err(Failure::maybe_ran(
                Code::Connection,
                "the browser closed it",
            )),
            Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                Ok(None)
            }
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                Ok(None)
            }
            Err(error) => Err(Failure::maybe_ran(Code::Connection, error.to_string())),
        }
    }
}

/// Repeats `step` until it yields a value or fails.
fn until<T>(mut step: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    loop {
        if let Some(value) = step()? {
            return Ok(value);
        }
    }
}

/// One message from Chromium.
#[derive(Debug, PartialEq)]
enum Incoming {
    Response {
        id: u64,
        outcome: std::result::Result<Value, String>,
    },
    Event(Event),
    Other,
}

#[derive(Deserialize)]
struct Raw {
    id: Option<u64>,
    method: Option<String>,
    #[serde(rename = "sessionId")]
    session: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Value,
    error: Option<RawError>,
}

#[derive(Deserialize)]
struct RawError {
    message: String,
}

impl Incoming {
    fn parse(text: &str) -> Self {
        let Ok(raw) = serde_json::from_str::<Raw>(text) else {
            return Self::Other;
        };
        match (raw.id, raw.method) {
            (Some(id), _) => Self::Response {
                id,
                outcome: raw.error.map_or(Ok(raw.result), |error| Err(error.message)),
            },
            (None, Some(method)) => Self::Event(Event {
                method,
                session: raw.session,
                params: raw.params,
            }),
            (None, None) => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Event, Incoming};

    #[test]
    fn responses_events_and_errors_are_told_apart() {
        assert_eq!(
            Incoming::parse(r#"{"id":3,"result":{"frameId":"F"}}"#),
            Incoming::Response {
                id: 3,
                outcome: Ok(json!({"frameId": "F"}))
            }
        );
        assert_eq!(
            Incoming::parse(r#"{"id":4,"error":{"code":-32000,"message":"No target"}}"#),
            Incoming::Response {
                id: 4,
                outcome: Err("No target".to_owned())
            }
        );
        assert_eq!(
            Incoming::parse(r#"{"method":"Page.lifecycleEvent","sessionId":"S","params":{}}"#),
            Incoming::Event(Event {
                method: "Page.lifecycleEvent".to_owned(),
                session: Some("S".to_owned()),
                params: json!({}),
            })
        );
        assert_eq!(Incoming::parse("not json"), Incoming::Other);
    }
}
