//! What a watch hands each tab and each event to.

use std::time::Duration;

use crate::cdp::{Answered, Connection, Event, text};
use crate::tab::Attached;

/// What a watch does in each tab and with each event.
pub(crate) trait Handler: Send + 'static {
    /// Whether Chromium holds each new tab at its start until [`Handler::attach`] sends
    /// [`RUN`](super::RUN) to it, so the tab does nothing the handler misses.
    const HOLD: bool = false;
    /// How long a stopping watch goes on reading what Chromium sends. It handles what it
    /// already read in any case.
    const DRAIN: Duration = Duration::ZERO;

    /// Turns on what the handler needs in a tab Chromium just attached the watch to.
    fn attach(&mut self, connection: &mut Connection, opened: &Opened);

    /// Runs once every tab open at the start is attached, before the watch says it is ready.
    fn ready(&mut self, _connection: &mut Connection) {}

    /// Handles any event but an attach.
    fn event(&mut self, connection: &mut Connection, event: &Event);

    /// Takes the answer to a command it sent with [`Outbox::ask`](crate::cdp::Outbox::ask),
    /// as JSON text or Chromium's error.
    fn answer(&mut self, _connection: &mut Connection, _id: u64, _result: Answered<'_>) {}

    /// Undoes, as the watch stops, what Chromium would keep after the watch's sessions go.
    fn stop(&mut self, _connection: &mut Connection) {}

    /// Runs on the watch's thread each time [`Watch::waker`](super::Watch::waker) wakes it.
    fn woken(&mut self, _connection: &mut Connection) {}
}

/// A tab Chromium attached a watch to.
#[derive(Clone)]
pub(crate) struct Opened {
    /// The watch's session on the tab, and the tab's id.
    pub(crate) tab: Attached,
    /// The browser context Chromium said the tab is in.
    pub(crate) context: Option<String>,
    /// The tab that opened it, if any.
    pub(crate) opener: Option<String>,
    /// Whether the tab was open when the watch started.
    pub(crate) open: bool,
}

/// The tab Chromium attached a watch to in `event`: the watch's session on it, and its id.
pub(crate) fn attached_to(event: &Event) -> Option<Attached> {
    let session = text(&event.params, "/sessionId")?.to_owned();
    let id = text(&event.params, "/targetInfo/targetId")?.to_owned();
    Some(Attached { session, id })
}

/// The tab that opened the tab Chromium attached a watch to in `event`, if any.
pub(crate) fn opener(event: &Event) -> Option<&str> {
    text(&event.params, "/targetInfo/openerId")
}
