//! Opening a DevTools connection within a deadline.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::net::{TcpStream, ToSocketAddrs};
use std::rc::Rc;
use std::time::Instant;

use tungstenite::protocol::WebSocketConfig;

use super::{COMMAND_TIMEOUT, Connection, Link};
use crate::failure::{Code, Failure, Result};

/// The largest message Chromium may send: a large page's `outerHTML` or a full-page
/// screenshot is tens of megabytes. Past it the connection fails instead of the process
/// running out of memory. Chromium sends each message in one frame, so a frame may be as large.
pub(crate) const MAX_MESSAGE: usize = 256 << 20;

impl Connection {
    /// Connects to a `ws://` DevTools address, as printed by `stophium serve`, within
    /// [`COMMAND_TIMEOUT`].
    pub(crate) fn open(ws_url: &str) -> Result<Self> {
        Self::open_until(ws_url, Instant::now() + COMMAND_TIMEOUT)
    }

    /// [`Connection::open`], failing once `until` passes: a browser that hangs still takes
    /// the TCP connection, from its kernel's backlog, and never answers the handshake. Writes
    /// fail after [`COMMAND_TIMEOUT`] from then on, so a browser that stops reading cannot
    /// hold a command forever either.
    pub(crate) fn open_until(ws_url: &str, until: Instant) -> Result<Self> {
        let failed = |at: &str, error: &dyn std::fmt::Display| {
            Failure::new(Code::Connection, format!("{at}: {error}"))
        };
        let host = ws_url
            .strip_prefix("ws://")
            .and_then(|rest| rest.split('/').next());
        let host = host.ok_or_else(|| failed(ws_url, &"expected a ws:// address"))?;
        let left = || {
            let left = until.saturating_duration_since(Instant::now());
            Some(left).filter(|left| !left.is_zero())
        };
        let late = || failed(host, &"no answer before the deadline");
        let address = host
            .to_socket_addrs()
            .map_err(|error| failed(host, &error))?
            .next();
        let address = address.ok_or_else(|| failed(host, &"no address"))?;
        let stream = TcpStream::connect_timeout(&address, left().ok_or_else(late)?);
        let stream = stream.map_err(|error| failed(host, &error))?;
        stream.set_nodelay(true).ok();
        let timeouts = |socket: &TcpStream, read, write| {
            socket.set_read_timeout(read)?;
            socket.set_write_timeout(write)
        };
        let wait = left().ok_or_else(late)?;
        timeouts(&stream, Some(wait), Some(wait)).map_err(|error| failed(host, &error))?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (socket, _) = tungstenite::client::client_with_config(ws_url, stream, Some(config))
            .map_err(|error| failed(ws_url, &error))?;
        let write = Some(COMMAND_TIMEOUT);
        timeouts(socket.get_ref(), None, write).map_err(|error| failed(host, &error))?;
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
            guarded: None,
        };
        Ok(Self {
            link: Rc::new(RefCell::new(link)),
        })
    }
}
