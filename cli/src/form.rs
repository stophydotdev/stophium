//! Driving a form through DevTools, without running script in the page: fields are found by
//! selector, only visible and enabled ones count, text goes in with `Input.insertText`, and
//! Enter or a click submits.

use std::iter;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cdp::{Connection, Event};
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::poll;
use crate::storage::origin_of;
use crate::tab::field;

/// How long a page may take to show the next form, or drop the last one, after a submit.
const STEP_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a submit may take to start a navigation. A page that logs in by script starts none.
const NAVIGATION_START: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(250);
const STARTED: &str = "Page.frameStartedLoading";
const STOPPED: &str = "Page.frameStoppedLoading";

/// One tab's DevTools session, with page events on, holding the form being filled.
pub(crate) struct Page<'a> {
    pub(crate) connection: &'a mut Connection,
    pub(crate) session: &'a str,
    pub(crate) frame: &'a str,
}

impl Page<'_> {
    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.connection.call(method, params, Some(self.session))
    }

    /// Polls until `ready` yields a value. A protocol error means the page is between
    /// documents, so polling goes on.
    pub(crate) fn wait<T>(
        &mut self,
        what: &str,
        mut ready: impl FnMut(&mut Self) -> Result<Option<T>>,
    ) -> Result<T> {
        let found = poll::until(STEP_TIMEOUT, POLL, || match ready(self) {
            Err(failure) if failure.code == Code::Protocol => None,
            outcome => outcome.transpose(),
        });
        found.unwrap_or_else(|| {
            let seconds = STEP_TIMEOUT.as_secs();
            let message = format!("no {what} within {seconds} seconds");
            Err(Failure::maybe_ran(Code::Login, message))
        })
    }

    /// Refuses to go on when the page has left `origin`.
    pub(crate) fn on_origin(&mut self, origin: &str) -> Result<()> {
        let tree = self.call("Page.getFrameTree", json!({}))?;
        let url = field(&tree, "/frameTree/frame/url", "Page.getFrameTree")?;
        if origin_of(&url).as_deref() == Some(origin) {
            return Ok(());
        }
        let message = format!("the page is not on {origin}, so nothing secret was typed there");
        Err(Failure::maybe_ran(Code::Login, message))
    }

    /// For each group of selectors, the first node matching one, in order, that is visible
    /// and enabled. One look at the document serves every group, since each look renumbers
    /// the nodes.
    pub(crate) fn find<const N: usize>(
        &mut self,
        groups: [&[&str]; N],
    ) -> Result<[Option<i64>; N]> {
        let document = self.call("DOM.getDocument", json!({"depth": 0}))?;
        let root = document
            .pointer("/root/nodeId")
            .cloned()
            .unwrap_or_default();
        let mut found = [None; N];
        for (slot, selectors) in found.iter_mut().zip(groups) {
            *slot = self.first_usable(&root, selectors)?;
        }
        Ok(found)
    }

    fn first_usable(&mut self, root: &Value, selectors: &[&str]) -> Result<Option<i64>> {
        let mut nodes = Vec::new();
        for selector in selectors {
            let params = json!({"nodeId": root, "selector": selector});
            let matched = self.call("DOM.querySelectorAll", params)?;
            let ids = matched.get("nodeIds").and_then(Value::as_array);
            nodes.extend(ids.into_iter().flatten().filter_map(Value::as_i64));
        }
        let mut usable = nodes.into_iter().map(|node| {
            let usable = self.usable(node);
            usable.map(|ok| ok.then_some(node)).transpose()
        });
        usable.find_map(|first| first).transpose()
    }

    /// Enabled, editable, laid out with a size, not wholly off the top or left of the page,
    /// and neither hidden nor transparent.
    fn usable(&mut self, node: i64) -> Result<bool> {
        let attributes = self.call("DOM.getAttributes", json!({"nodeId": node}))?;
        let attributes: Vec<&str> = attributes
            .get("attributes")
            .and_then(Value::as_array)
            .map_or_default(|attributes| attributes.iter().filter_map(Value::as_str).collect());
        let blocked = attributes.chunks(2).any(|pair| match pair {
            ["disabled" | "readonly", _] => true,
            ["type", kind] => kind.eq_ignore_ascii_case("hidden"),
            _ => false,
        });
        let Some(rect) = self.border(node) else {
            return Ok(false);
        };
        if blocked || rect.is_empty() || rect.x + rect.width <= 0.0 || rect.y + rect.height <= 0.0 {
            return Ok(false);
        }
        let style = self.call("CSS.getComputedStyleForNode", json!({"nodeId": node}))?;
        let properties = style.get("computedStyle").and_then(Value::as_array);
        let hidden = properties.into_iter().flatten().any(|property| {
            let text = |key| property.get(key).and_then(Value::as_str);
            match (text("name"), text("value")) {
                (Some("visibility"), value) => value != Some("visible"),
                (Some("opacity"), value) => value == Some("0"),
                _ => false,
            }
        });
        Ok(!hidden)
    }

    /// The node's border box, or `None` when it has none.
    fn border(&mut self, node: i64) -> Option<element::Rect> {
        let model = self.call("DOM.getBoxModel", json!({"nodeId": node})).ok()?;
        let quad = model.pointer("/model/border")?.as_array()?;
        element::bounds(&quad.iter().filter_map(Value::as_f64).collect::<Vec<_>>())
    }

    /// Replaces the field's text with `text`.
    pub(crate) fn type_into(&mut self, node: i64, text: &str) -> Result<()> {
        self.call("DOM.scrollIntoViewIfNeeded", json!({"nodeId": node}))?;
        self.call("DOM.focus", json!({"nodeId": node}))?;
        let select_all = json!({"type": "rawKeyDown", "commands": ["selectAll"]});
        self.call("Input.dispatchKeyEvent", select_all)?;
        self.call("Input.dispatchKeyEvent", json!({"type": "keyUp"}))?;
        self.call("Input.insertText", json!({"text": text}))?;
        Ok(())
    }

    /// Clicks the element `selector` names, else presses Enter in `field`, then waits for any
    /// navigation that starts to finish loading, so no poll sees a page between documents.
    pub(crate) fn submit(&mut self, field: i64, selector: Option<&str>) -> Result<()> {
        self.forget_loads();
        match selector {
            Some(selector) => self.click(selector)?,
            None => self.press_enter(field)?,
        }
        self.follow(NAVIGATION_START, STEP_TIMEOUT)?;
        Ok(())
    }

    /// Drops the frame's load events read so far, so [`Self::follow`] sees only later ones.
    pub(crate) fn forget_loads(&mut self) {
        let page = (self.session, self.frame);
        for method in [STARTED, STOPPED] {
            let stale = |event: &Event| loading(event, method, page);
            let connection = &mut *self.connection;
            iter::from_fn(|| connection.wait_for(stale, Duration::ZERO, method).ok())
                .for_each(drop);
        }
    }

    /// Waits up to `start` for the frame to start loading a document and, when it does, up to
    /// `load` for it to finish. Says whether one started.
    pub(crate) fn follow(&mut self, start: Duration, load: Duration) -> Result<bool> {
        let page = (self.session, self.frame);
        let started = |event: &Event| loading(event, STARTED, page);
        if self.connection.wait_for(started, start, STARTED).is_err() {
            return Ok(false);
        }
        let stopped = |event: &Event| loading(event, STOPPED, page);
        self.connection.wait_for(stopped, load, "the next page")?;
        Ok(true)
    }

    fn press_enter(&mut self, field: i64) -> Result<()> {
        self.call("DOM.focus", json!({"nodeId": field}))?;
        for (kind, text) in [("keyDown", "\r"), ("keyUp", "")] {
            let key = json!({
                "type": kind,
                "key": "Enter",
                "code": "Enter",
                "windowsVirtualKeyCode": 13,
                "text": text,
            });
            self.call("Input.dispatchKeyEvent", key)?;
        }
        Ok(())
    }

    fn click(&mut self, selector: &str) -> Result<()> {
        let [button] = self.find([&[selector]])?;
        let button = button.ok_or_else(|| {
            Failure::maybe_ran(Code::Login, "nothing visible matches --submit-selector")
        })?;
        self.call("DOM.scrollIntoViewIfNeeded", json!({"nodeId": button}))?;
        let (x, y) = self
            .border(button)
            .map_or((0.0, 0.0), element::Rect::center);
        for kind in ["mousePressed", "mouseReleased"] {
            let click = json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1});
            self.call("Input.dispatchMouseEvent", click)?;
        }
        Ok(())
    }
}

/// Whether `event` is `method` on the frame of `page`, a session and its frame.
fn loading(event: &Event, method: &str, (session, frame): (&str, &str)) -> bool {
    event.method == method
        && event.session.as_deref() == Some(session)
        && event.params.get("frameId").and_then(Value::as_str) == Some(frame)
}
