//! One DevTools WebSocket: commands out, responses and events back, all on the caller's thread.

mod incoming;
mod kept;
mod spent;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::TcpStream;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use crate::failure::{Code, Failure, Result};
use crate::limit::Budget;
use crate::tab::field;
pub(crate) use incoming::Event;
use incoming::{Incoming, Outcome};

/// How long a DevTools command may take before it fails.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Events nobody waited for are kept for a later wait, up to this many.
const KEPT_EVENTS: usize = 1_000;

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
    /// The isolated world it made last in each frame, by the target whose session reaches the
    /// frame and the frame's id. A frame that moves to another process is reached through
    /// another target, where the same context id means another world.
    worlds: HashMap<(String, String), i64>,
    /// The command this connection works for, while one does.
    budget: Option<Rc<Budget>>,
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
        let link = Link {
            socket,
            next_id: 0,
            events: VecDeque::new(),
            sessions: HashMap::new(),
            worlds: HashMap::new(),
            budget: None,
        };
        Ok(Self {
            link: Rc::new(RefCell::new(link)),
        })
    }

    /// Sends a command, to a page session or the browser, and returns its result.
    pub(crate) fn call(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value> {
        self.call_as(method, params, session)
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
        let id = link.send(method, params, session)?;
        link.reply_as(id, method, COMMAND_TIMEOUT)
    }

    /// Sends a command without waiting. Its answer is dropped unless [`Connection::reply`]
    /// waits for it next.
    pub(crate) fn send(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<u64> {
        self.link.borrow_mut().send(method, params, session)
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

    /// A session on the target: the one this connection attached before, while Chromium keeps
    /// it, else a new one.
    pub(crate) fn attach(&mut self, target: &str) -> Result<String> {
        let kept = self.link.borrow().sessions.get(target).cloned();
        if let Some(session) = kept {
            return Ok(session);
        }
        let params = json!({"targetId": target, "flatten": true});
        let attached = self.call("Target.attachToTarget", params, None)?;
        let session = field(&attached, "/sessionId", "Target.attachToTarget")?;
        self.link
            .borrow_mut()
            .sessions
            .insert(target.to_owned(), session.clone());
        self.meter(&session)?;
        Ok(session)
    }
}

impl Link {
    fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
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
        serde_json::from_str(outcome.map_err(failed)?.get())
            .map_err(|error| failed(error.to_string()))
    }

    fn wait_for(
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

    fn answer_to(&mut self, id: u64, incoming: Incoming) -> Option<Outcome> {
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
            let tick = match &self.budget {
                Some(budget) => budget.check(what).map(|()| budget.tick())?,
                None => None,
            };
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
                .ok_or_else(|| Failure::maybe_ran(Code::Timeout, what))?;
            self.read(tick.map_or(left, |tick| tick.min(left)))
        })
    }

    /// One read from the socket. `None` when it waited `left` without a message, a signal
    /// interrupted the wait, or it got a control frame.
    fn read(&mut self, left: Duration) -> Result<Option<Incoming>> {
        self.socket
            .get_mut()
            .set_read_timeout(Some(left))
            .map_err(|error| Failure::maybe_ran(Code::Connection, error.to_string()))?;
        match self.socket.read() {
            Ok(Message::Text(text)) => Ok(Some(self.parse(&text))),
            Ok(Message::Close(_)) => Err(Failure::maybe_ran(
                Code::Connection,
                "the browser closed it",
            )),
            Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                Ok(None)
            }
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(Failure::maybe_ran(Code::Connection, error.to_string())),
        }
    }

    /// Reads one message, forgetting the session it names when Chromium detached it.
    fn parse(&mut self, text: &str) -> Incoming {
        let incoming = Incoming::parse(text);
        if let Incoming::Event(event) = &incoming
            && self.metered(event)
        {
            return Incoming::Other;
        }
        if let Incoming::Event(event) = &incoming
            && event.method == "Target.detachedFromTarget"
        {
            let gone = event.params.get("sessionId").and_then(Value::as_str);
            self.sessions
                .retain(|_, session| Some(session.as_str()) != gone);
        }
        incoming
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
