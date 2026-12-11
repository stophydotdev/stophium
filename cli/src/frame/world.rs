//! The frame's isolated world: the elements commands resolve in it and the functions they call
//! on them, which the page's own scripts cannot see. Chromium makes a new world for every
//! `Page.createIsolatedWorld`, even under a name it was given before, and each lives as long as
//! its document, so a world made in the frame's current document by an earlier command, or on
//! a kept connection, is used again; once the frame shows another document, a new one is made.

use std::time::Duration;

use serde_json::{Value, json};

use super::{Frame, thrown};
use crate::carried::World;
use crate::cdp::{field, unknown};
use crate::failure::{Code, Failure, Result};
use crate::target;

impl Frame {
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

    /// Calls `function` in the frame's isolated world with the elements `nodes` names as its
    /// arguments, all resolved at once, and returns the JSON value it gives back. An element
    /// that is gone comes as `null`.
    pub(crate) fn call_with(&mut self, nodes: &[u64], function: &str) -> Result<Value> {
        let reply = self.in_world(|frame, world| frame.call_with_in(world, nodes, function))?;
        if let Some(thrown) = thrown(&reply) {
            return Err(Failure::maybe_ran(Code::Protocol, thrown));
        }
        Ok(reply.pointer("/result/value").cloned().unwrap_or_default())
    }

    /// [`Frame::call_with`] in the world `world`.
    fn call_with_in(&mut self, world: i64, nodes: &[u64], function: &str) -> Result<Value> {
        let resolve = |node| {
            let params = json!({"backendNodeId": node, "executionContextId": world});
            ("DOM.resolveNode", params)
        };
        self.document = None;
        let session = Some(self.place.session.as_str());
        let calls = nodes.iter().map(resolve).collect();
        let resolved = self.connection.all_together(calls, session)?;
        let argument = |reply: Result<Value>| {
            let object = reply
                .ok()
                .and_then(|reply| reply.pointer("/object/objectId").cloned());
            object.map_or_else(
                || json!({"value": null}),
                |object| json!({"objectId": object}),
            )
        };
        let arguments: Vec<Value> = resolved.into_iter().map(argument).collect();
        let params = json!({"executionContextId": world, "functionDeclaration": function,
            "arguments": arguments, "returnByValue": true});
        self.call("Runtime.callFunctionOn", params)
    }

    /// The element as an object in the frame's isolated world.
    pub(crate) fn object(&mut self, node: u64) -> Result<String> {
        if let Some(object) = self.objects.get(&node) {
            return Ok(object.clone());
        }
        self.in_world(|frame, world| {
            let params = json!({"backendNodeId": node, "executionContextId": world});
            let reply = frame.call("DOM.resolveNode", params)?;
            let object = field(&reply, "/object/objectId", "DOM.resolveNode")?;
            frame.objects.insert(node, object.clone());
            Ok(object)
        })
    }

    /// Calls `function` with the first element `selector` matches in the frame's document as
    /// `this`, in its isolated world, as [`Frame::query`] and then [`Frame::call_on`] would,
    /// in one call: `arguments` are `{"value": ...}` ones. `None` when no element matches.
    pub(crate) fn call_on_first(
        &mut self,
        selector: &str,
        function: &str,
        arguments: &[Value],
    ) -> Result<Option<Value>> {
        let quoted = Value::String(selector.to_owned());
        let values: Vec<Value> = arguments
            .iter()
            .map(|given| given.get("value").cloned().unwrap_or_default())
            .collect();
        let expression = format!(
            "(() => {{ let found; try {{ found = document.querySelector({quoted}); }} catch {{ return 'invalid'; }} return found ? [({function}).apply(found, {})] : null; }})()",
            Value::Array(values)
        );
        match self.evaluate(&expression)? {
            Value::Array(found) => Ok(Some(found.first().cloned().unwrap_or_default())),
            Value::String(invalid) if invalid == "invalid" => {
                let message = format!("`{selector}` is not a valid CSS selector{}", target::OTHERS);
                Err(Failure::new(Code::Usage, message))
            }
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_) => Ok(None),
        }
    }

    /// The value of `expression` in the frame's isolated world, awaited.
    pub(crate) fn evaluate(&mut self, expression: &str) -> Result<Value> {
        self.evaluating(expression, None)
    }

    /// [`Frame::evaluate`], failing with `timeout` once `limit` passes without an answer, as
    /// from a page too busy to run it.
    pub(crate) fn evaluate_for(&mut self, expression: &str, limit: Duration) -> Result<Value> {
        self.evaluating(expression, Some(limit))
    }

    fn evaluating(&mut self, expression: &str, limit: Option<Duration>) -> Result<Value> {
        let reply = self.in_world(|frame, world| frame.evaluate_in(world, expression, limit))?;
        if let Some(thrown) = thrown(&reply) {
            return Err(Failure::maybe_ran(Code::Protocol, thrown));
        }
        Ok(reply.pointer("/result/value").cloned().unwrap_or_default())
    }

    /// `Runtime.evaluate` of `expression` in the world `world`, waiting up to `limit` for its
    /// answer, or as long as any call waits for `None`.
    fn evaluate_in(
        &mut self,
        world: i64,
        expression: &str,
        limit: Option<Duration>,
    ) -> Result<Value> {
        let params = json!({"expression": expression, "contextId": world, "silent": true,
            "returnByValue": true, "awaitPromise": true});
        let Some(limit) = limit else {
            return self.call("Runtime.evaluate", params);
        };
        self.document = None;
        let session = Some(self.place.session.as_str());
        let id = self.connection.send("Runtime.evaluate", params, session)?;
        self.connection.reply(id, "Runtime.evaluate", limit)
    }

    /// The backend node id of the first element `selector` matches in the frame's document,
    /// in document order, found without a script where the browser can, else from its
    /// isolated world; `None` when none does. Fails with
    /// `usage` for a selector that is not valid CSS.
    pub(crate) fn query(&mut self, selector: &str) -> Result<Option<u64>> {
        match self.read_node(self.first(selector), "") {
            Err(failure) if unknown(&failure) => {}
            read => {
                let found = read.map_err(|failure| target::invalid(selector, failure))?;
                return Ok(found.map(|(node, _)| node));
            }
        }
        let Some(object) = self.query_object(selector)? else {
            return Ok(None);
        };
        let described = self.call("DOM.describeNode", json!({"objectId": object}));
        self.hold(&described?, object).map(Some)
    }

    /// The first element `selector` matches, as [`Frame::query`] finds it, as an object in the
    /// frame's isolated world, before its node id is known: calls can take it as `objectId`.
    pub(crate) fn query_object(&mut self, selector: &str) -> Result<Option<String>> {
        let quoted = Value::String(selector.to_owned()).to_string();
        let expression = format!("document.querySelector({quoted})");
        let found = self.in_world(|frame, world| {
            let params = json!({"expression": expression, "contextId": world, "silent": true});
            frame.call("Runtime.evaluate", params)
        })?;
        if found.get("exceptionDetails").is_some() {
            let message = format!("`{selector}` is not a valid CSS selector{}", target::OTHERS);
            return Err(Failure::new(Code::Usage, message));
        }
        Ok(crate::cdp::text(&found, "/result/objectId").map(str::to_owned))
    }

    /// The backend node id in `described`, an answer to `DOM.describeNode` for `object`, which
    /// later calls on that node use.
    pub(crate) fn hold(&mut self, described: &Value, object: String) -> Result<u64> {
        let node = described
            .pointer("/node/backendNodeId")
            .and_then(Value::as_u64);
        let node = node.ok_or_else(|| {
            Failure::new(Code::Protocol, "DOM.describeNode returned no backendNodeId")
        })?;
        self.objects.insert(node, object);
        Ok(node)
    }

    /// Runs `step` in the frame's isolated world: the one this command used, else the one an
    /// earlier command made in the frame's current document, else a new one when that one is
    /// gone or there is none.
    fn in_world<T>(&mut self, mut step: impl FnMut(&mut Self, i64) -> Result<T>) -> Result<T> {
        if let Some(world) = self.world {
            return step(self, world);
        }
        let loader = match self.document.take() {
            Some(loader) => loader,
            None => self.loader()?,
        };
        let (target, frame) = (self.place.target.clone(), self.place.id.clone());
        let known = self.connection.world(&target, &frame, &loader);
        let reused = known.and_then(|world| {
            self.enter_world(world);
            step(self, world).ok()
        });
        if let Some(done) = reused {
            return Ok(done);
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
        self.enter_world(id);
        step(self, id)
    }

    /// Works in `world` from now on; objects resolved in another world are forgotten.
    fn enter_world(&mut self, world: i64) {
        if self.world != Some(world) {
            self.objects.clear();
        }
        self.world = Some(world);
    }
}
