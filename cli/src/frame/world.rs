//! Script in the frame's isolated world, which the page's own scripts cannot see.
//!
//! Chromium makes a new isolated world for every `Page.createIsolatedWorld`, even under a name
//! it was given before, and each world lives as long as its document. A connection kept across
//! commands reuses the world it made in a frame until the frame shows another document.

use serde_json::{Value, json};

use super::Frame;
use crate::failure::{Code, Failure, Result};
use crate::tab::field;

impl Frame {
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

    /// The element as an object in the frame's isolated world. A world kept from an earlier
    /// command is gone once the frame shows another document; then the element is resolved
    /// again in a new world.
    pub(crate) fn object(&mut self, node: u64) -> Result<String> {
        let kept = self.world.is_none() && self.kept_world().is_some();
        match self.resolve(node) {
            Err(_) if kept => {
                self.world = Some(self.new_world()?);
                self.resolve(node)
            }
            resolved => resolved,
        }
    }

    fn resolve(&mut self, node: u64) -> Result<String> {
        let world = match self.world.or_else(|| self.kept_world()) {
            Some(world) => world,
            None => self.new_world()?,
        };
        self.world = Some(world);
        let resolve = json!({"backendNodeId": node, "executionContextId": world});
        let resolved = self.call("DOM.resolveNode", resolve)?;
        field(&resolved, "/object/objectId", "DOM.resolveNode")
    }

    fn new_world(&mut self) -> Result<i64> {
        let created = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId": self.place.id, "worldName": ""}),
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
        let place = &self.place;
        self.connection.keep_world(&place.target, &place.id, world);
        Ok(world)
    }

    /// The world a kept connection made in this frame, through the same process, before.
    fn kept_world(&self) -> Option<i64> {
        self.connection.world(&self.place.target, &self.place.id)
    }
}
