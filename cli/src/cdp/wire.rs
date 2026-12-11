//! The WebSocket under a [`Link`]: opened by a deadline, then one message at a time, read
//! before a deadline, and written before the connection's own when it has one.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use serde_json::Value;
use tungstenite::Message;
use tungstenite::protocol::WebSocketConfig;

use super::incoming::Incoming;
use super::{Link, until};
use crate::failure::{Code, Failure, Result};

/// How far a read may run past its deadline rather than set the socket's read timeout again:
/// setting it is a system call, and a burst of messages is read one after another well within
/// this.
const ARMED_WITHIN: Duration = Duration::from_millis(1);

/// A link to the DevTools address `ws_url`, connected and past its WebSocket handshake by
/// `deadline`. A failure once it passed is a `timeout`.
pub(super) fn connect(ws_url: &str, deadline: Instant) -> Result<Link> {
    let failed = |at: &str, error: &dyn std::fmt::Display| {
        let late = Instant::now() >= deadline;
        let code = if late {
            Code::Timeout
        } else {
            Code::Connection
        };
        Failure::new(code, format!("{at}: {error}"))
    };
    let host = ws_url
        .strip_prefix("ws://")
        .and_then(|rest| rest.split('/').next());
    let host = host.ok_or_else(|| failed(ws_url, &"expected a ws:// address"))?;
    let address = host
        .to_socket_addrs()
        .ok()
        .and_then(|mut found| found.next());
    let address = address.ok_or_else(|| failed(host, &"no address"))?;
    let left = || {
        let left = deadline.checked_duration_since(Instant::now());
        let left = left.filter(|left| !left.is_zero());
        left.ok_or_else(|| failed(ws_url, &"no answer in time"))
    };
    let stream = TcpStream::connect_timeout(&address, left()?);
    let stream = stream.map_err(|error| failed(host, &error))?;
    stream.set_nodelay(true).ok();
    let waits = [
        stream.set_read_timeout(Some(left()?)),
        stream.set_write_timeout(Some(left()?)),
    ];
    waits
        .into_iter()
        .collect::<std::io::Result<()>>()
        .map_err(|error| failed(host, &error))?;
    let config = WebSocketConfig::default()
        .max_message_size(None)
        .max_frame_size(None);
    let (socket, _) = tungstenite::client::client_with_config(ws_url, stream, Some(config))
        .map_err(|error| failed(ws_url, &error))?;
    socket.get_ref().set_write_timeout(None).ok();
    Ok(Link {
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
        asked: HashSet::new(),
        answers: VecDeque::new(),
        deadline: None,
    })
}

impl Link {
    /// The next message, read before `deadline`, and the connection's own deadline, and while
    /// the budget lasts.
    pub(super) fn next(&mut self, deadline: Instant, what: &str) -> Result<Incoming> {
        let deadline = self.deadline.map_or(deadline, |own| own.min(deadline));
        until(|| {
            let tick = match &self.budget {
                Some(budget) => budget.check(what).map(|()| budget.tick())?,
                None => None,
            };
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
                .ok_or_else(|| Failure::maybe_ran(Code::Timeout, what))?;
            self.arm(tick.map_or(left, |tick| tick.min(left)))?;
            self.read()
        })
    }

    /// One message, or `None` when none came before the read timed out, would have blocked, or
    /// a signal cut the wait short. Takes what the byte meter counts, keeps the answers to
    /// commands sent with [`Outbox::ask`](super::Outbox::ask) for the watch, and forgets the
    /// session Chromium detached.
    pub(super) fn read(&mut self) -> Result<Option<Incoming>> {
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
        let incoming = self.keep_early(incoming);
        let incoming = match self.inline(incoming) {
            Incoming::Answer(id, outcome) if self.asked.remove(&id) => {
                self.answers.push_back((id, outcome));
                Incoming::Other
            }
            incoming @ (Incoming::Answer(..) | Incoming::Event(_) | Incoming::Other) => incoming,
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
            let gone = gone.map(str::to_owned);
            self.forget_early(gone.as_deref());
        }
        Ok(Some(incoming))
    }

    /// Gives the socket's writes what is left until the connection's own deadline, for one
    /// opened with [`Connection::open_by`](super::Connection::open_by); fails once none is.
    pub(super) fn arm_writes(&mut self, what: &str) -> Result<()> {
        let Some(deadline) = self.deadline else {
            return Ok(());
        };
        let left = deadline.checked_duration_since(Instant::now());
        let left = left.filter(|left| !left.is_zero());
        let late = || Failure::new(Code::Timeout, format!("{what}: no time left to send it"));
        let set = self
            .socket
            .get_mut()
            .set_write_timeout(Some(left.ok_or_else(late)?));
        set.map_err(|error| Failure::new(Code::Connection, error.to_string()))
    }

    /// Gives the socket's reads `wait` as their timeout, unless the timeout they have is within
    /// [`ARMED_WITHIN`] of it.
    fn arm(&mut self, wait: Duration) -> Result<()> {
        if self
            .armed
            .is_some_and(|armed| armed.abs_diff(wait) <= ARMED_WITHIN)
        {
            return Ok(());
        }
        let set = self.socket.get_mut().set_read_timeout(Some(wait));
        set.map_err(|error| Failure::maybe_ran(Code::Connection, error.to_string()))?;
        self.armed = Some(wait);
        Ok(())
    }
}
