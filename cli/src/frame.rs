//! The frame that page commands read and act in, reached through DevTools sessions: the tab's
//! main frame, the frame `stophium frame` chose, or the frame a ref belongs to.

mod place;
#[cfg(test)]
mod tests;
mod world;

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, current};
use crate::failure::{Code, Failure, Result};
use crate::reference::Tag;
use crate::session::Record;
use crate::tab::{self, Tab, field};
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
    world: Option<i64>,
}

/// The part of the page in view: how far it is scrolled, and its size, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Viewport {
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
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
        let (record, mut connection, tab) = current(context)?;
        let attached = tab::attach(&mut connection, &tab)?;
        let main = Place::main(attached.session, attached.frame);
        let mut frame = Frame {
            connection,
            place: main.clone(),
            tab: main,
            world: None,
        };
        if let Some(chosen) = record.carried.frames.get(&tab.id) {
            frame.enter(chosen)?;
        }
        Ok(Self { record, tab, frame })
    }

    /// Saves this tab as the one later commands use.
    pub(crate) fn save(&mut self, context: &Context) -> Result<()> {
        self.record.tab = Some(self.tab.id.clone());
        context.store.save(&context.session, &self.record)
    }
}

impl Frame {
    /// Moves to `place`, a frame this connection reached before.
    pub(crate) fn go(&mut self, place: Place) {
        if place != self.place {
            self.place = place;
            self.world = None;
        }
    }

    /// The frame's entry in `Page.getFrameTree`: its id, URL and `loaderId`.
    pub(crate) fn info(&mut self) -> Result<Value> {
        let tree = self.call("Page.getFrameTree", json!({}))?;
        let mut frames = Vec::new();
        place::flatten(tree.get("frameTree"), &mut frames);
        let id = Some(self.place.id.as_str());
        frames
            .into_iter()
            .find(|frame| frame.get("id").and_then(Value::as_str) == id)
            .cloned()
            .ok_or_else(|| {
                Failure::new(
                    Code::NotFound,
                    "the chosen frame is no longer on the page; `stophium frame main` goes back to the page",
                )
            })
    }

    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.connection
            .call(method, params, Some(&self.place.session))
    }

    /// Calls the tab's own session: input goes there, so the page's layers decide what the
    /// pointer reaches, as for a person.
    pub(crate) fn top_call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.connection
            .call(method, params, Some(&self.tab.session))
    }

    /// The id of the frame's current document. Every navigation to a new document changes it.
    pub(crate) fn loader(&mut self) -> Result<String> {
        field(&self.info()?, "/loaderId", "Page.getFrameTree")
    }

    /// The tag refs to the frame's current document carry.
    pub(crate) fn tag(&mut self) -> Result<Tag> {
        Ok(Tag::of(&self.loader()?, self.in_main()))
    }

    /// Whether the frame is the tab's main frame.
    pub(crate) fn in_main(&self) -> bool {
        self.place.id == self.tab.id
    }

    /// The part of the frame's process's root frame in view, in CSS pixels. Boxes of elements
    /// in the frame are given in it.
    pub(crate) fn viewport(&mut self) -> Result<Viewport> {
        let session = self.place.session.clone();
        self.viewport_in(&session)
    }

    /// The part of the tab's page in view, in CSS pixels.
    pub(crate) fn top_viewport(&mut self) -> Result<Viewport> {
        let session = self.tab.session.clone();
        self.viewport_in(&session)
    }

    /// The viewport of the root frame of the process `session` reaches.
    pub(crate) fn viewport_in(&mut self, session: &str) -> Result<Viewport> {
        let metrics = self
            .connection
            .call("Page.getLayoutMetrics", json!({}), Some(session))?;
        let size = |name| {
            metrics
                .pointer(&format!("/cssLayoutViewport/{name}"))?
                .as_f64()
        };
        let missing = || Failure::new(Code::Protocol, "Page.getLayoutMetrics returned no viewport");
        Ok(Viewport {
            left: size("pageX").ok_or_else(missing)?,
            top: size("pageY").ok_or_else(missing)?,
            width: size("clientWidth").ok_or_else(missing)?,
            height: size("clientHeight").ok_or_else(missing)?,
        })
    }

    /// The DOM node id of the frame's document, for `DOM.querySelector` and the like.
    pub(crate) fn document(&mut self) -> Result<i64> {
        let document = self.call("DOM.getDocument", json!({"depth": 0}))?;
        let root = document.pointer("/root/nodeId").and_then(Value::as_i64);
        if !self.place.inner {
            return root
                .ok_or_else(|| Failure::new(Code::Protocol, "DOM.getDocument returned no root"));
        }
        let owner = self.call("DOM.getFrameOwner", json!({"frameId": self.place.id}))?;
        let owner = json!({"backendNodeId": owner.get("backendNodeId")});
        let described = self.call("DOM.describeNode", owner)?;
        let content = described
            .pointer("/node/contentDocument/backendNodeId")
            .cloned();
        let pushed = self.call(
            "DOM.pushNodesByBackendIdsToFrontend",
            json!({"backendNodeIds": [content]}),
        )?;
        pushed
            .pointer("/nodeIds/0")
            .and_then(Value::as_i64)
            .filter(|id| *id != 0)
            .ok_or_else(|| Failure::new(Code::Protocol, "the frame has no document"))
    }
}
