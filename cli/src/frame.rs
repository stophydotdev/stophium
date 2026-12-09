//! The frame that page commands read and act in, reached through DevTools sessions: the tab's
//! main frame, the frame `stophium frame` chose, or the frame a ref belongs to.

mod place;
#[cfg(test)]
mod tests;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::cdp::{Connection, field, text};
use crate::commands::{Context, current};
use crate::failure::{Code, Failure, Result};
use crate::reference::Tag;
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
    /// The isolated world made, or found still alive, in this frame by this command.
    world: Option<i64>,
}

/// The part of the page in view: how far it is scrolled, and its size, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub(crate) struct Viewport {
    #[serde(rename = "pageX")]
    pub(crate) left: f64,
    #[serde(rename = "pageY")]
    pub(crate) top: f64,
    #[serde(rename = "clientWidth")]
    pub(crate) width: f64,
    #[serde(rename = "clientHeight")]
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
        let main = Place {
            session: attached.session,
            target: attached.frame.clone(),
            id: attached.frame,
            inner: false,
            hops: Vec::new(),
        };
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
        context.save(&self.record)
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
        let frames = tree.get("frameTree").map_or_default(place::flatten);
        let mut frames = frames.into_iter();
        let found = frames.find(|frame| text(frame, "/id") == Some(&self.place.id));
        found.cloned().ok_or_else(place::gone)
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

    /// The viewport of the root frame of the process `session` reaches.
    pub(crate) fn viewport_in(&mut self, session: &str) -> Result<Viewport> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Metrics {
            css_layout_viewport: Viewport,
        }
        let metrics: Metrics =
            self.connection
                .call_as("Page.getLayoutMetrics", json!({}), Some(session))?;
        Ok(metrics.css_layout_viewport)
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

    /// Calls `function` with the element as `this` in the frame's isolated world, and returns
    /// the JSON value it gives back. `arguments` are `Runtime.CallArgument`s: `{"value": ...}`,
    /// or `{"objectId": ...}` from [`Frame::object`]. Objects live as long as the DevTools
    /// session and the document.
    pub(crate) fn call_on(
        &mut self,
        node: u64,
        function: &str,
        arguments: &[Value],
    ) -> Result<Value> {
        let object = self.object(node)?;
        let reply = self.call(
            "Runtime.callFunctionOn",
            json!({"objectId": object, "functionDeclaration": function, "arguments": arguments, "returnByValue": true, "awaitPromise": true}),
        )?;
        if let Some(thrown) = thrown(&reply) {
            return Err(Failure::maybe_ran(Code::Protocol, thrown));
        }
        Ok(reply.pointer("/result/value").cloned().unwrap_or_default())
    }

    /// The element as an object in the frame's isolated world, which the page's own scripts
    /// cannot see. Chromium makes a new world for every `Page.createIsolatedWorld`, even under
    /// a name it was given before, and each lives as long as its document, so a connection
    /// kept across commands reuses the world it made in a frame; once the frame shows another
    /// document, the element is resolved again in a new world.
    pub(crate) fn object(&mut self, node: u64) -> Result<String> {
        let (target, id) = (&self.place.target, &self.place.id);
        let kept = self.world.is_none();
        let reused = self.world.or_else(|| self.connection.world(target, id));
        let resolved = reused.map(|world| self.resolve(node, world));
        if let Some(resolved) = resolved.filter(|resolved| resolved.is_ok() || !kept) {
            return resolved;
        }
        let created = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId": self.place.id, "worldName": ""}),
        )?;
        let world = created.get("executionContextId").and_then(Value::as_i64);
        let world = world.ok_or_else(|| {
            Failure::new(
                Code::Protocol,
                "Page.createIsolatedWorld returned no context",
            )
        })?;
        let place = &self.place;
        self.connection.keep_world(&place.target, &place.id, world);
        self.resolve(node, world)
    }

    fn resolve(&mut self, node: u64, world: i64) -> Result<String> {
        self.world = Some(world);
        let params = json!({"backendNodeId": node, "executionContextId": world});
        field(
            &self.call("DOM.resolveNode", params)?,
            "/object/objectId",
            "DOM.resolveNode",
        )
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
