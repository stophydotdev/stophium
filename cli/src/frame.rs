//! The frame that page commands read and act in, reached through DevTools sessions: the tab's
//! main frame, the frame `stophium frame` chose, or the frame a ref belongs to.

mod place;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::carried::World;
use crate::cdp::{Call, Connection, field, text};
use crate::commands::{Context, current};
use crate::element::Rect;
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
    /// The elements resolved in that world, by backend node id, as remote object ids.
    objects: HashMap<u64, String>,
    /// The loader id of the frame's document as the frame's last call read it, until another
    /// call goes: the isolated world the next element is resolved in is looked up by it.
    document: Option<String>,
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
        connection.know_worlds(&record.carried.worlds);
        let attached = tab::attach_sending(&mut connection, &tab)?;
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
            world: None,
            objects: HashMap::new(),
            document: None,
        };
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
        crate::element::viewport_of(metrics)
    }

    /// Makes the calls in the frame's session together, and returns each one's result.
    pub(crate) fn together<const N: usize>(
        &mut self,
        calls: [(&str, Value); N],
    ) -> Result<[Result<Value>; N]> {
        self.document = None;
        self.connection.together(calls, Some(&self.place.session))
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
    /// session and the document. An element resolved earlier in the command is resolved again
    /// when the call on it fails, as after its document went away.
    pub(crate) fn call_on(
        &mut self,
        node: u64,
        function: &str,
        arguments: &[Value],
    ) -> Result<Value> {
        let kept = self.objects.contains_key(&node);
        let reply = match self.run_on(node, function, arguments) {
            Err(failure) if kept && failure.code == Code::Protocol => {
                self.objects.clear();
                self.run_on(node, function, arguments)
            }
            reply => reply,
        }?;
        if let Some(thrown) = thrown(&reply) {
            return Err(Failure::maybe_ran(Code::Protocol, thrown));
        }
        Ok(reply.pointer("/result/value").cloned().unwrap_or_default())
    }

    fn run_on(&mut self, node: u64, function: &str, arguments: &[Value]) -> Result<Value> {
        let object = self.object(node)?;
        self.call(
            "Runtime.callFunctionOn",
            json!({"objectId": object, "functionDeclaration": function, "arguments": arguments, "returnByValue": true, "awaitPromise": true}),
        )
    }

    /// The element as an object in the frame's isolated world, which the page's own scripts
    /// cannot see. Chromium makes a new world for every `Page.createIsolatedWorld`, even under
    /// a name it was given before, and each lives as long as its document, so a world made in
    /// the frame's current document by an earlier command, or on a kept connection, is used
    /// again; once the frame shows another document, the element is resolved in a new world.
    pub(crate) fn object(&mut self, node: u64) -> Result<String> {
        if let Some(object) = self.objects.get(&node) {
            return Ok(object.clone());
        }
        if let Some(world) = self.world {
            return self.resolve(node, world);
        }
        let loader = match self.document.take() {
            Some(loader) => loader,
            None => self.loader()?,
        };
        let (target, frame) = (self.place.target.clone(), self.place.id.clone());
        if let Some(world) = self.connection.world(&target, &frame, &loader)
            && let Ok(object) = self.resolve(node, world)
        {
            return Ok(object);
        }
        let created = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId": frame, "worldName": ""}),
        )?;
        let id = created.get("executionContextId").and_then(Value::as_i64);
        let id = id.ok_or_else(|| {
            Failure::new(
                Code::Protocol,
                "Page.createIsolatedWorld returned no context",
            )
        })?;
        let world = World {
            target,
            frame,
            loader,
            id,
        };
        self.connection.keep_world(world);
        self.resolve(node, id)
    }

    fn resolve(&mut self, node: u64, world: i64) -> Result<String> {
        if self.world != Some(world) {
            self.objects.clear();
        }
        self.world = Some(world);
        let params = json!({"backendNodeId": node, "executionContextId": world});
        let reply = self.call("DOM.resolveNode", params)?;
        let object = field(&reply, "/object/objectId", "DOM.resolveNode")?;
        self.objects.insert(node, object.clone());
        Ok(object)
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
