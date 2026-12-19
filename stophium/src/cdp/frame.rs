//! The frame that page commands read and act in, reached through DevTools sessions: the tab's
//! main frame, the frame `stophium frame` chose, or the frame a ref belongs to.

mod place;
#[cfg(test)]
mod tests;
mod world;

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::browser::tab::{self, Tab};
use crate::cdp::element::Rect;
use crate::cdp::reference::Tag;
use crate::cdp::{Call, Connection, field, text};
use crate::cli::commands::{Context, current_attached};
use crate::cli::session::Record;
use crate::failure::{Code, Failure, Result};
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
    /// The isolated world made, or found still alive, in this frame by this command.
    world: Option<i64>,
    /// The elements resolved in that world, by backend node id, as remote object ids.
    objects: HashMap<u64, String>,
    /// The loader id of the frame's document as the frame's last call read it, until another
    /// call goes: the isolated world the next element is resolved in is looked up by it.
    document: Option<String>,
    /// Answers read early for an element, by backend node id, that its next read takes.
    pub(crate) primed: Option<(u64, [Result<Value>; 3])>,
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
        connection.know_worlds(&record.carried.worlds);
        tab::enable_sending(&mut connection, &attached)?;
        let mut frame = Frame::main(connection, attached);
        if let Some(chosen) = record.carried.frames.get(&tab.id) {
            frame.enter(chosen)?;
        }
        Ok(Self { record, tab, frame })
    }

    /// Saves this tab as the one later commands use, with the isolated worlds they can use again.
    pub(crate) fn save(&mut self, context: &Context) -> Result<()> {
        self.record.carried.worlds = self.frame.connection.worlds();
        context.keep(&mut self.record, &self.tab.id)
    }
}

impl Frame {
    pub(crate) fn main(connection: Connection, attached: tab::Attached) -> Self {
        let main = Place {
            session: attached.session,
            target: attached.id.clone(),
            id: attached.id,
            inner: false,
            hops: Vec::new(),
        };
        Self {
            connection,
            place: main.clone(),
            tab: main,
            world: None,
            objects: HashMap::new(),
            document: None,
            primed: None,
        }
    }

    /// Moves to `place`, a frame this connection reached before.
    pub(crate) fn go(&mut self, place: Place) {
        if place != self.place {
            self.place = place;
            self.world = None;
            self.objects.clear();
            self.document = None;
        }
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
        self.document = None;
        self.connection
            .call(method, params, Some(&self.place.session))
    }

    /// Sends a command to the frame's session without waiting for its answer; the session's
    /// later commands run after it.
    pub(crate) fn send(&mut self, method: &str, params: Value) -> Result<()> {
        self.document = None;
        let session = Some(self.place.session.as_str());
        self.connection.send(method, params, session).map(drop)
    }

    /// Calls the tab's own session: input goes there, so the page's layers decide what the
    /// pointer reaches, as for a person.
    pub(crate) fn top_call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.document = None;
        self.connection
            .call(method, params, Some(&self.tab.session))
    }

    /// Sends a command to the tab's own session without waiting for its answer; the session's
    /// later commands run after it.
    pub(crate) fn top_send(&mut self, method: &str, params: Value) -> Result<()> {
        self.document = None;
        let session = Some(self.tab.session.as_str());
        self.connection.send(method, params, session).map(drop)
    }

    /// Makes every call in the tab's own session for about the time of one, in order.
    pub(crate) fn top_calls(&mut self, calls: Vec<Call>) -> Result<()> {
        self.document = None;
        self.connection.pipeline(calls, Some(&self.tab.session))
    }

    /// The id of the frame's current document. Every navigation to a new document changes it.
    pub(crate) fn loader(&mut self) -> Result<String> {
        let loader = field(&self.info()?, "/loaderId", "Page.getFrameTree")?;
        self.document = Some(loader.clone());
        Ok(loader)
    }

    /// The tag refs to the frame's current document carry.
    pub(crate) fn tag(&mut self) -> Result<Tag> {
        Ok(Tag::of(&self.loader()?, self.in_main()))
    }

    /// Whether the frame runs in the tab's own process, reached through the tab's session.
    pub(crate) fn in_tab_session(&self) -> bool {
        self.place.session == self.tab.session
    }

    /// Whether the frame is the tab's main frame.
    pub(crate) fn in_main(&self) -> bool {
        self.place.id == self.tab.id
    }

    /// The part of the frame's process's root frame in view, in CSS pixels. Boxes of elements
    /// in the frame are given in it.
    pub(crate) fn viewport(&mut self) -> Result<Rect> {
        let session = self.place.session.clone();
        self.viewport_in(&session)
    }

    /// The viewport of the root frame of the process `session` reaches.
    pub(crate) fn viewport_in(&mut self, session: &str) -> Result<Rect> {
        let metrics = self
            .connection
            .call("Page.getLayoutMetrics", json!({}), Some(session))?;
        crate::cdp::element::viewport_of(metrics)
    }

    /// Makes the calls in the frame's session together, and returns each one's result.
    pub(crate) fn together<const N: usize>(
        &mut self,
        calls: [(&str, Value); N],
    ) -> Result<[Result<Value>; N]> {
        self.document = None;
        self.connection.together(calls, Some(&self.place.session))
    }

    /// Reads a node with `DOM.readNode`, which runs no script: the element `node` names, or
    /// the first one a selector matches in the frame's document, as [`Frame::first`] gives it;
    /// and `what` it read, `None` for what only a script reads, such as the value of an element
    /// that is no form field. `None` when a selector matches nothing. Fails as an unknown method
    /// in a browser without stophium's patches.
    pub(crate) fn read_node(
        &mut self,
        node: Value,
        what: &str,
    ) -> Result<Option<(u64, Option<Value>)>> {
        let mut params = node;
        if let Some(fields) = params.as_object_mut() {
            fields.insert("what".to_owned(), what.into());
        }
        let reply = self.call("DOM.readNode", params)?;
        let found = reply.get("nodeId").and_then(Value::as_u64);
        Ok(found.map(|found| (found, reply.get("value").cloned())))
    }

    /// Names, for [`Frame::read_node`], the first element `selector` matches in the frame's
    /// document.
    pub(crate) fn first(&self, selector: &str) -> Value {
        json!({"selector": selector, "frameId": self.place.id})
    }

    /// The DOM node id of the frame's document, for `DOM.querySelector` and the like.
    pub(crate) fn document(&mut self) -> Result<i64> {
        let document = self.call("DOM.getDocument", json!({"depth": 0}))?;
        let mut root = document.pointer("/root/nodeId").cloned();
        if self.place.inner {
            let owner = self.call("DOM.getFrameOwner", json!({"frameId": self.place.id}))?;
            let owner = json!({"backendNodeId": owner.get("backendNodeId")});
            let described = self.call("DOM.describeNode", owner)?;
            let content = described.pointer("/node/contentDocument/backendNodeId");
            let content = json!({"backendNodeIds": [content]});
            let pushed = self.call("DOM.pushNodesByBackendIdsToFrontend", content)?;
            root = pushed.pointer("/nodeIds/0").cloned();
        }
        let root = root.and_then(|root| root.as_i64()).filter(|id| *id != 0);
        root.ok_or_else(|| Failure::new(Code::Protocol, "the frame has no document"))
    }
}

/// The first line of what a script threw, from a `Runtime` reply; `None` when it threw nothing.
pub(crate) fn thrown(reply: &Value) -> Option<String> {
    let exception = reply.get("exceptionDetails")?;
    let said = ["/exception/description", "/exception/value", "/text"]
        .iter()
        .find_map(|at| exception.pointer(at)?.as_str());
    let first = said.and_then(|text| text.lines().next());
    Some(first.unwrap_or("script threw").to_owned())
}
