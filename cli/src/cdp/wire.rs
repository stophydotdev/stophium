//! The WebSocket under a [`Link`]: one message at a time, read before a deadline.

use std::io::ErrorKind;
use std::time::{Duration, Instant};

use serde_json::Value;
use tungstenite::Message;

use super::incoming::Incoming;
use super::{Link, until};
use crate::failure::{Code, Failure, Result};

/// How far a read may run past its deadline rather than set the socket's read timeout again:
/// setting it is a system call, and a burst of messages is read one after another well within
/// this.
const ARMED_WITHIN: Duration = Duration::from_millis(1);

impl Link {
    /// The next message, read before `deadline` and while the budget lasts.
    pub(super) fn next(&mut self, deadline: Instant, what: &str) -> Result<Incoming> {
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
    /// a signal cut the wait short. Takes what the byte meter counts and forgets the session
    /// Chromium detached.
    pub(super) fn read(&mut self) -> Result<Option<Incoming>> {
        let incoming = match self.socket.read() {
            Ok(Message::Text(text)) => Incoming::parse(&stophium_core::cdp::mend_surrogates(&text)),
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
        let incoming = self.inline(incoming);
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
