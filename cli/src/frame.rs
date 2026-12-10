//! The frame that page commands read and act in, reached through DevTools sessions: the tab's
//! main frame, or the frame a ref belongs to.

mod place;
#[cfg(test)]
mod tests;

use serde_json::{Value, json};

use crate::cdp::{Connection, field, text};
use crate::commands::{Context, current_attached};
use crate::failure::Result;
use crate::session::Record;
use crate::tab::{self, Tab};
use place::Place;

/// A DevTools connection standing in one frame of a tab. A frame in another process, such as
/// a cross-site iframe, has a session of its own; one in its parent's process shares the
/// parent's.
pub(crate) struct Frame {
    pub(crate) connection: Connection,
    /// The frame commands work in now.
    pub(crate) place: Place,
    /// The tab's main frame.
    tab: Place,
}

/// What a page command works on: the session's record, its tab and the frame in that tab.
pub(crate) struct Scope {
    pub(crate) record: Record,
    pub(crate) tab: Tab,
    pub(crate) frame: Frame,
}

impl Scope {
    /// The session's current tab, and the frame chosen in it or else its main frame.
    pub(crate) fn open(context: &Context) -> Result<Self> {
        let (record, mut connection, tab, attached) = current_attached(context)?;
        tab::enable_sending(&mut connection, &attached)?;
        let main = Place {
            session: attached.session,
            target: attached.id.clone(),
            id: attached.id,
            inner: false,
            hops: Vec::new(),
        };
        let mut frame = Frame {
            connection,
            place: main.clone(),
            tab: main,
        };
        if let Some(chosen) = record.carried.frames.get(&tab.id) {
            frame.enter(chosen)?;
        }
        Ok(Self { record, tab, frame })
    }

    /// Saves this tab as the one later commands use.
    pub(crate) fn save(&mut self, context: &Context) -> Result<()> {
        context.keep(&mut self.record, &self.tab.id)
    }
}

impl Frame {
    /// Moves to `place`, a frame this connection reached before.
    pub(crate) fn go(&mut self, place: Place) {
        self.place = place;
    }

    /// The frame's entry in `Page.getFrameTree`: its id, URL and `loaderId`.
    pub(crate) fn info(&mut self) -> Result<Value> {
        let tree = self.call("Page.getFrameTree", json!({}))?;
        let frames = tree.get("frameTree").map_or_default(place::flatten);
        let mut frames = frames.into_iter();
        let found = frames.find(|frame| text(frame, "/id") == Some(&self.place.id));
        found.cloned().ok_or_else(place::gone)
    }

    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.connection
            .call(method, params, Some(&self.place.session))
    }

    /// The id of the frame's current document. Every navigation to a new document changes it.
    pub(crate) fn loader(&mut self) -> Result<String> {
        field(&self.info()?, "/loaderId", "Page.getFrameTree")
    }

    /// Whether the frame is the tab's main frame.
    pub(crate) fn in_main(&self) -> bool {
        self.place.id == self.tab.id
    }
}
