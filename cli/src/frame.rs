//! The frame that page commands read and act in, reached through one DevTools session: the
//! tab's main frame, or the frame `stophium frame` chose.

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, current};
use crate::failure::{Code, Failure, Result};
use crate::input::Point;
use crate::reference::{Letters, letters};
use crate::session::Record;
use crate::tab::{self, Tab, field};

/// A DevTools session on the frame a command works in. A frame in another process, such as
/// a cross-site iframe, has a session of its own; one in the tab's process shares the tab's.
pub(crate) struct Frame {
    pub(crate) connection: Connection,
    pub(crate) session: String,
    pub(crate) id: String,
    /// A frame inside the session's main frame, whose document is not the session's own.
    inner: bool,
    /// For a frame in another process: the tab's session and the `<iframe>` element in it.
    top: Option<Top>,
    world: Option<i64>,
}

/// The tab's own DevTools session, and the backend node id of the `<iframe>` that holds a
/// frame running in another process.
struct Top {
    session: String,
    owner: u64,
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
        let mut frame = Frame {
            connection,
            session: attached.session,
            id: attached.frame,
            inner: false,
            top: None,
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
    /// Moves to the frame with `id`: through its own session when it runs in another process,
    /// else through this one.
    pub(crate) fn enter(&mut self, id: &str) -> Result<()> {
        let targets = self.connection.call("Target.getTargets", json!({}), None)?;
        let own_process = targets
            .get("targetInfos")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|target| {
                target.get("targetId").and_then(Value::as_str) == Some(id)
                    && target.get("type").and_then(Value::as_str) == Some("iframe")
            });
        self.world = None;
        if own_process {
            let owner = self.owner_of(id)?;
            let attached = self.connection.call(
                "Target.attachToTarget",
                json!({"targetId": id, "flatten": true}),
                None,
            )?;
            let session = field(&attached, "/sessionId", "Target.attachToTarget")?;
            let tab = std::mem::replace(&mut self.session, session);
            self.top = Some(Top {
                session: tab,
                owner,
            });
            id.clone_into(&mut self.id);
            self.inner = false;
            return Ok(());
        }
        id.clone_into(&mut self.id);
        self.inner = true;
        self.info().map(|_| ())
    }

    /// The `<iframe>` element holding the frame `id`, by its backend node id.
    fn owner_of(&mut self, id: &str) -> Result<u64> {
        let owner = self.call("DOM.getFrameOwner", json!({"frameId": id}))?;
        owner
            .get("backendNodeId")
            .and_then(Value::as_u64)
            .ok_or_else(|| Failure::new(Code::Protocol, "DOM.getFrameOwner returned no node"))
    }

    /// The frame's entry in `Page.getFrameTree`: its id, URL and `loaderId`.
    pub(crate) fn info(&mut self) -> Result<Value> {
        let tree = self.call("Page.getFrameTree", json!({}))?;
        tree.get("frameTree")
            .and_then(|root| find_frame(root, &self.id))
            .cloned()
            .ok_or_else(|| {
                Failure::new(
                    Code::NotFound,
                    "the chosen frame is no longer on the page; `stophium frame main` goes back to the page",
                )
            })
    }

    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.connection.call(method, params, Some(&self.session))
    }

    /// Calls the tab's own session: input goes there, so the page's layers decide what the
    /// pointer reaches, as for a person.
    pub(crate) fn top_call(&mut self, method: &str, params: Value) -> Result<Value> {
        let session = self
            .top
            .as_ref()
            .map_or(&self.session, |top| &top.session)
            .clone();
        self.connection.call(method, params, Some(&session))
    }

    /// The `<iframe>` element in the tab's document that holds this frame, when the frame
    /// runs in another process.
    pub(crate) fn owner(&self) -> Option<u64> {
        self.top.as_ref().map(|top| top.owner)
    }

    /// `point`, given in this frame's viewport, in the tab's viewport.
    pub(crate) fn in_tab(&mut self, point: Point) -> Result<Point> {
        let Some(owner) = self.owner() else {
            return Ok(point);
        };
        let model = self.top_call("DOM.getBoxModel", json!({"backendNodeId": owner}))?;
        let corner = |index: usize| {
            model
                .pointer(&format!("/model/content/{index}"))
                .and_then(Value::as_f64)
        };
        let (Some(left), Some(top)) = (corner(0), corner(1)) else {
            return Err(Failure::new(
                Code::Hidden,
                "the frame's <iframe> has no box on the page",
            ));
        };
        Ok(Point {
            x: point.x + left,
            y: point.y + top,
        })
    }

    /// The id of the frame's current document. Every navigation to a new document changes it.
    pub(crate) fn loader(&mut self) -> Result<String> {
        field(&self.info()?, "/loaderId", "Page.getFrameTree")
    }

    /// The part of the frame in view, in CSS pixels.
    pub(crate) fn viewport(&mut self) -> Result<Viewport> {
        viewport(&self.call("Page.getLayoutMetrics", json!({}))?)
    }

    /// The part of the tab's page in view, in CSS pixels.
    pub(crate) fn top_viewport(&mut self) -> Result<Viewport> {
        viewport(&self.top_call("Page.getLayoutMetrics", json!({}))?)
    }

    /// The DOM node id of the frame's document, for `DOM.querySelector` and the like.
    pub(crate) fn document(&mut self) -> Result<i64> {
        let document = self.call("DOM.getDocument", json!({"depth": 0}))?;
        let root = document.pointer("/root/nodeId").and_then(Value::as_i64);
        if !self.inner {
            return root
                .ok_or_else(|| Failure::new(Code::Protocol, "DOM.getDocument returned no root"));
        }
        let owner = self.call("DOM.getFrameOwner", json!({"frameId": self.id}))?;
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
