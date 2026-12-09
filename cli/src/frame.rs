//! The frame that page commands read and act in, reached through one DevTools session.

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, current};
use crate::failure::{Code, Failure, Result};
use crate::session::Record;
use crate::tab::{self, Tab};

/// A DevTools session on the frame a command works in.
pub(crate) struct Frame {
    pub(crate) connection: Connection,
    session: String,
    pub(crate) id: String,
}

/// What a page command works on: the session's record, its tab and the frame in that tab.
pub(crate) struct Scope {
    pub(crate) record: Record,
    pub(crate) tab: Tab,
    pub(crate) frame: Frame,
}

impl Scope {
    /// The session's current tab and its main frame.
    pub(crate) fn open(context: &Context) -> Result<Self> {
        let (record, mut connection, tab) = current(context)?;
        let attached = tab::attach(&mut connection, &tab)?;
        let frame = Frame {
            connection,
            session: attached.session,
            id: attached.frame,
        };
        Ok(Self { record, tab, frame })
    }

    /// Saves this tab as the one later commands use.
    pub(crate) fn save(&mut self, context: &Context) -> Result<()> {
        self.record.tab = Some(self.tab.id.clone());
        context.store.save(&context.session, &self.record)
    }
}

impl Frame {
    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.connection.call(method, params, Some(&self.session))
    }

    /// The id of the frame's current document. Every navigation to a new document changes it.
    pub(crate) fn loader(&mut self) -> Result<String> {
        let tree = self.call("Page.getFrameTree", json!({}))?;
        tree.get("frameTree")
            .and_then(|root| find_frame(root, &self.id))
            .and_then(|frame| frame.get("loaderId"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Failure::new(Code::NoTab, "the frame is no longer on the page"))
    }
}

/// The frame with `id` in a `Page.getFrameTree` node or below it.
fn find_frame<'t>(node: &'t Value, id: &str) -> Option<&'t Value> {
    let frame = node.get("frame")?;
    if frame.get("id").and_then(Value::as_str) == Some(id) {
        return Some(frame);
    }
    node.get("childFrames")?
        .as_array()?
        .iter()
        .find_map(|child| find_frame(child, id))
}
