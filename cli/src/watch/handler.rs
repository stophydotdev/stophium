//! What a watch hands each tab and each event to.

use std::time::Duration;

use crate::cdp::{Connection, Event, text};
use crate::tab::Attached;

/// What a watch does in each tab and with each event.
pub(crate) trait Handler: Send + 'static {
    /// Whether Chromium holds each new tab at its start until [`Handler::attach`] sends
    /// [`RUN`](super::RUN) to it, so the tab does nothing the handler misses.
    const HOLD: bool = false;
    /// How long a stopping watch goes on reading what Chromium sends. It handles what it
    /// already read in any case.
    const DRAIN: Duration = Duration::ZERO;

    /// Takes note that the tab `id` was opened by the tab `opener`, as Chromium attaches the
    /// watch to it.
    fn opened(&mut self, _id: &str, _opener: &str) {}

    /// Turns on what the handler needs in a tab Chromium just attached the watch to: `open`
    /// for one that was open when the watch started.
    fn attach(&mut self, connection: &mut Connection, tab: &Attached, open: bool);

    /// Runs once every tab open at the start is attached, before the watch says it is ready.
    fn ready(&mut self, _connection: &mut Connection) {}

    /// Handles any event but an attach.
    fn event(&mut self, connection: &mut Connection, event: &Event);

    /// Undoes, as the watch stops, what Chromium would keep after the watch's sessions go.
    fn stop(&mut self, _connection: &mut Connection) {}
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
