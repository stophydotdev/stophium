//! One DevTools WebSocket: commands out, responses and events back, all on the caller's thread.

mod incoming;
mod kept;
mod pipeline;
mod watching;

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

use crate::carried::World;
use crate::failure::{Code, Failure, Result};
use crate::limit::Budget;
use incoming::{Incoming, Outcome};
pub(crate) use incoming::{field, text};
pub(crate) use pipeline::Call;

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
    /// The isolated world it knows of in each frame's document, oldest first.
    worlds: Vec<World>,
    /// The command this connection works for, while one does.
    budget: Option<Rc<Budget>>,
}

/// An event Chromium sent, with the session it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Event {
    pub(crate) method: String,
    pub(crate) session: Option<String>,
    pub(crate) params: Value,
}

impl Connection {
    /// Connects to a `ws://` DevTools address, as printed by `stophium serve`.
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
        };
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
        let id = link.send(method, params, session)?;
        link.reply_as(id, method, COMMAND_TIMEOUT)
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

    /// A session on the target: the one this connection attached before, while Chromium keeps
    /// it, else a new one. Under a byte cap it turns on the network events the cap counts,
    /// which changes nothing a page can observe.
    pub(crate) fn attach(&mut self, target: &str) -> Result<String> {
        if let Some(session) = self.link.borrow().sessions.get(target) {
            return Ok(session.clone());
        }
        let params = json!({"targetId": target, "flatten": true});
        let attached = self.call("Target.attachToTarget", params, None);
        self.attached(target, attached)
    }

    /// [`Connection::attach`], with `call` sent to the browser at the same time, so both take
    /// one round trip. Returns `call`'s result, and the session or why the attach failed.
    pub(crate) fn attach_with(
        &mut self,
        target: &str,
        (method, params): (&str, Value),
    ) -> Result<(Value, Result<String>)> {
        if self.link.borrow().sessions.contains_key(target) {
            let answer = self.call(method, params, None)?;
            return Ok((answer, self.attach(target)));
        }
        let attach = json!({"targetId": target, "flatten": true});
        let calls = [(method, params), ("Target.attachToTarget", attach)];
        let [answer, attached] = self.together(calls, None)?;
        Ok((answer?, self.attached(target, attached)))
    }

    /// The session in an answer to `Target.attachToTarget`, kept for `target`.
    fn attached(&mut self, target: &str, attached: Result<Value>) -> Result<String> {
        let session = field(&attached?, "/sessionId", "Target.attachToTarget")?;
        (self.link.borrow_mut().sessions).insert(target.to_owned(), session.clone());
        if self.metering() {
            self.call("Network.enable", json!({}), Some(&session))?;
        }
        Ok(session)
    }
}

impl Link {
    fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.next_id += 1;
        let mut command = Map::new();
        command.insert("id".to_owned(), self.next_id.into());
        command.insert("method".to_owned(), method.into());
        command.insert("params".to_owned(), params);
        if let Some(session) = session {
            command.insert("sessionId".to_owned(), session.into());
        }
        let text = Value::Object(command).to_string();
        let sent = self.socket.send(Message::text(text));
        sent.map_err(|error| Failure::new(Code::Connection, error.to_string()))?;
        Ok(self.next_id)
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

    /// Keeps an event nobody waited for, for a later wait, up to [`KEPT_EVENTS`]. Gives nothing
    /// back to the wait that read it.
    fn keep<T>(&mut self, event: Event) -> Option<T> {
        if self.events.len() == KEPT_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
        None
    }

    /// The next message, read before `deadline` and while the budget lasts.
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
            let wait = Some(tick.map_or(left, |tick| tick.min(left)));
            let set = self.socket.get_mut().set_read_timeout(wait);
            set.map_err(|error| Failure::maybe_ran(Code::Connection, error.to_string()))?;
            self.read()
        })
    }

    /// One message, or `None` when none came before the read timed out, would have blocked, or
    /// a signal cut the wait short. Takes what the byte meter counts and forgets the session
    /// Chromium detached.
    fn read(&mut self) -> Result<Option<Incoming>> {
        let incoming = match self.socket.read() {
            Ok(Message::Text(text)) => Incoming::parse(&text),
            Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                Incoming::Other
            }
            Ok(Message::Close(_)) => {
                let closed = Failure::maybe_ran(Code::Connection, "the browser closed it");
                return Err(closed);
            }
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(Failure::maybe_ran(Code::Connection, error.to_string())),
        };
        let Incoming::Event(event) = &incoming else {
            return Ok(Some(incoming));
        };
        if self.metered(event) {
            return Ok(Some(Incoming::Other));
        }
        if event.method == "Target.detachedFromTarget" {
            let gone = event.params.get("sessionId").and_then(Value::as_str);
            self.sessions
                .retain(|_, session| Some(session.as_str()) != gone);
        }
        Ok(Some(incoming))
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
