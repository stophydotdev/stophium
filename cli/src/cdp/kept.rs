//! A connection kept from one command to the next, as `batch` and `mcp` keep theirs. Before
//! each command it drops what Chromium sent since the last one; after each, it detaches the
//! sessions the command attached, so the page runs between commands as it does between plain
//! commands. A session holds what its commands turned on: the accessibility tree, which the
//! page keeps up to date while any session holds it and `Accessibility.disable` leaves alone
//! unless `Accessibility.enable` turned it on; the DOM agent; and every remote object.

use std::io::ErrorKind;

use serde_json::json;
use tungstenite::Message;

use super::{Connection, Link, until};
use crate::failure::{Code, Failure, Result};

impl Connection {
    /// The isolated world this connection made last in the frame, reached through the session
    /// on `target`. It is gone with the frame's document.
    pub(crate) fn world(&self, target: &str, frame: &str) -> Option<i64> {
        let key = (target.to_owned(), frame.to_owned());
        self.link.borrow().worlds.get(&key).copied()
    }

    pub(crate) fn keep_world(&mut self, target: &str, frame: &str, world: i64) {
        let worlds = &mut self.link.borrow_mut().worlds;
        worlds.insert((target.to_owned(), frame.to_owned()), world);
    }

    /// Reads and drops what Chromium sent before now, so a command on a kept connection sees
    /// only what happens once it starts, as on a new one. Fails once the browser has gone.
    pub(crate) fn drain(&mut self) -> Result<()> {
        self.link.borrow_mut().drain()
    }

    /// Detaches every session this connection attached, without waiting:
    /// [`Connection::drain`] drops the answers. Isolated worlds outlive their session, so the
    /// next command still finds them.
    pub(crate) fn detach_all(&mut self) {
        let link = &mut *self.link.borrow_mut();
        let sessions: Vec<String> = link.sessions.drain().map(|(_, session)| session).collect();
        for session in sessions {
            let detach = json!({"sessionId": session});
            link.send("Target.detachFromTarget", detach, None).ok();
        }
    }
}

impl Link {
    fn drain(&mut self) -> Result<()> {
        self.wait_to_read(false)?;
        let drained = until(|| self.read_now());
        self.wait_to_read(true)?;
        self.events.clear();
        drained
    }

    /// One read that does not wait: `Some` once nothing is left to read.
    fn read_now(&mut self) -> Result<Option<()>> {
        match self.socket.read() {
            Ok(Message::Text(text)) => {
                self.parse(&text);
                Ok(None)
            }
            Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                Ok(None)
            }
            Ok(Message::Close(_)) => Err(Failure::new(Code::Connection, "the browser closed it")),
            Err(tungstenite::Error::Io(error)) if error.kind() == ErrorKind::WouldBlock => {
                Ok(Some(()))
            }
            Err(error) => Err(Failure::new(Code::Connection, error.to_string())),
        }
    }

    fn wait_to_read(&mut self, wait: bool) -> Result<()> {
        let stream = self.socket.get_mut();
        stream
            .set_nonblocking(!wait)
            .map_err(|error| Failure::new(Code::Connection, error.to_string()))
    }
}
