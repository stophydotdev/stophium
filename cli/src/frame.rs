//! The frame that page commands read and act in, reached through one DevTools session.

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, current};
use crate::failure::{Code, Failure, Result};
use crate::reference::{Letters, letters};
use crate::session::Record;
use crate::tab::{self, Tab, field};

/// A DevTools session on the frame a command works in.
pub(crate) struct Frame {
    pub(crate) connection: Connection,
    session: String,
    pub(crate) id: String,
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
    /// The session's current tab and its main frame.
    pub(crate) fn open(context: &Context) -> Result<Self> {
        let (record, mut connection, tab) = current(context)?;
        let attached = tab::attach(&mut connection, &tab)?;
        let frame = Frame {
            connection,
            session: attached.session,
            id: attached.frame,
            world: None,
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

    /// The part of the frame in view, in CSS pixels.
    pub(crate) fn viewport(&mut self) -> Result<Viewport> {
        viewport(&self.call("Page.getLayoutMetrics", json!({}))?)
    }

    /// The DOM node id of the frame's document, for `DOM.querySelector` and the like.
    pub(crate) fn document(&mut self) -> Result<i64> {
        let document = self.call("DOM.getDocument", json!({"depth": 0}))?;
        document
            .pointer("/root/nodeId")
            .and_then(Value::as_i64)
            .ok_or_else(|| Failure::new(Code::Protocol, "DOM.getDocument returned no root"))
    }

    /// The letters refs to the frame's current document carry.
    pub(crate) fn letters(&mut self) -> Result<Letters> {
        Ok(letters(&self.loader()?))
    }

    /// Calls `function` with the element as `this` in an isolated world, which the page's own
    /// scripts cannot see, and returns the JSON value it gives back. `arguments` are
    /// `Runtime.CallArgument`s: `{"value": ...}`, or `{"objectId": ...}` from [`Frame::object`].
    /// Objects live until the command's DevTools session ends.
    pub(crate) fn call_on(
        &mut self,
        node: u64,
        function: &str,
        arguments: &[Value],
    ) -> Result<Value> {
        let object = self.object(node)?;
        let reply = self.call(
            "Runtime.callFunctionOn",
            json!({
                "objectId": object,
                "functionDeclaration": function,
                "arguments": arguments,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )?;
        if let Some(exception) = reply.get("exceptionDetails") {
            let description = exception
                .pointer("/exception/description")
                .or_else(|| exception.get("text"))
                .and_then(Value::as_str)
                .and_then(|text| text.lines().next())
                .unwrap_or("script threw");
            return Err(Failure::maybe_ran(Code::Protocol, description));
        }
        Ok(reply
            .pointer("/result/value")
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// The element as an object in the frame's isolated world.
    pub(crate) fn object(&mut self, node: u64) -> Result<String> {
        let world = self.world()?;
        let resolved = self.call(
            "DOM.resolveNode",
            json!({"backendNodeId": node, "executionContextId": world}),
        )?;
        field(&resolved, "/object/objectId", "DOM.resolveNode")
    }

    /// The frame's isolated world. One per frame and DevTools session; asking again by the
    /// same name returns the same one.
    fn world(&mut self) -> Result<i64> {
        if let Some(world) = self.world {
            return Ok(world);
        }
        let created = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId": self.id, "worldName": ""}),
        )?;
        let world = created
            .get("executionContextId")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                Failure::new(
                    Code::Protocol,
                    "Page.createIsolatedWorld returned no context",
                )
            })?;
        self.world = Some(world);
        Ok(world)
    }
}

/// The layout viewport in a `Page.getLayoutMetrics` reply.
fn viewport(metrics: &Value) -> Result<Viewport> {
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
