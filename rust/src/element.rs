//! One element held in the isolated world, and the checks an action waits on.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::page::Page;

/// Why the element cannot take the action yet, or `null` once it can. Throws when it never
/// will, such as filling a checkbox.
const STATE: &str = r"function (needs) {
  const box = this.getBoundingClientRect();
  const fillable = this.localName === 'textarea' || this.isContentEditable
    || (this.localName === 'input' && ['text', 'search', 'email', 'url', 'tel', 'password', 'number'].includes(this.type));
  const checks = {
    visible: () => (box.width > 0 && box.height > 0 && this.checkVisibility({ visibilityProperty: true })) || 'not visible',
    enabled: () => !(this.matches(':disabled') || this.closest('[aria-disabled=true i]')) || 'disabled',
    editable: () => {
      if (!fillable) throw new Error(`<${this.localName}${this.type ? ` type=${this.type}` : ''}> cannot be filled`);
      return this.matches(':read-write') || 'read-only';
    },
  };
  for (const need of needs) {
    const met = checks[need]();
    if (met !== true) return `element is ${met}`;
  }
  return null;
}";

/// After two animation frames, the middle of the element's part in the viewport when the
/// element held still and a click there would reach it; why not otherwise. A hidden tab gets
/// no frames, so each wait also ends after 100 ms.
const POINT: &str = r"async function () {
  const frame = () => new Promise((done) => { requestAnimationFrame(done); setTimeout(done, 100); });
  const before = this.getBoundingClientRect();
  await frame();
  await frame();
  const box = this.getBoundingClientRect();
  if (['x', 'y', 'width', 'height'].some((side) => box[side] !== before[side])) return 'element is moving';
  const left = Math.max(box.left, 0), right = Math.min(box.right, innerWidth);
  const top = Math.max(box.top, 0), bottom = Math.min(box.bottom, innerHeight);
  if (left >= right || top >= bottom) return 'element is outside the viewport';
  const x = (left + right) / 2, y = (top + bottom) / 2;
  const hit = document.elementFromPoint(x, y);
  if (hit && this.contains(hit)) return { x, y };
  if (!hit) return `nothing takes pointer events at ${x},${y}`;
  const id = hit.id ? ` id=${JSON.stringify(hit.id)}` : '';
  const classes = hit.getAttribute('class') ? ` class=${JSON.stringify(hit.getAttribute('class'))}` : '';
  return `<${hit.localName}${id}${classes}> intercepts pointer events`;
}";

/// What an action needs of its element before it goes ahead.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Need {
    Visible,
    Enabled,
    Editable,
}

/// One try at an action: done, or why it has to wait.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Attempt<T> {
    Done(T),
    Waiting(String),
}

impl Attempt<()> {
    /// Runs `next` once this attempt is done, and passes on why it waits otherwise.
    pub(crate) fn then<T>(self, next: impl FnOnce() -> Result<Attempt<T>>) -> Result<Attempt<T>> {
        match self {
            Self::Done(()) => next(),
            Self::Waiting(reason) => Ok(Attempt::Waiting(reason)),
        }
    }
}

/// A point in the viewport, in CSS pixels.
#[derive(Deserialize)]
pub(crate) struct Point {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

/// A reference to one element from the isolated world. Dropping it lets the page free it.
pub(crate) struct Element<'p> {
    page: &'p Page<'p>,
    object: String,
}

impl<'p> Element<'p> {
    pub(crate) fn new(page: &'p Page<'p>, object: String) -> Self {
        Self { page, object }
    }

    /// Calls `function` with the element as `this`, awaits it, and reads back its value.
    pub(crate) fn call<T: DeserializeOwned>(
        &self,
        function: &str,
        arguments: &[Value],
    ) -> Result<T> {
        let arguments: Vec<Value> = arguments
            .iter()
            .map(|value| json!({ "value": value }))
            .collect();
        let reply = self.page.call(
            "Runtime.callFunctionOn",
            json!({
                "objectId": self.object,
                "functionDeclaration": function,
                "arguments": arguments,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )?;
        let value = result_of(reply)?
            .get_mut("value")
            .map_or(Value::Null, Value::take);
        serde_json::from_value(value).map_err(|error| Error::Page(error.to_string()))
    }

    /// Whether the element meets `needs` now.
    pub(crate) fn state(&self, needs: &[Need]) -> Result<Attempt<()>> {
        self.call(STATE, &[json!(needs)])
    }

    /// Scrolls the element into view, then finds where a click would reach it.
    pub(crate) fn click_point(&self) -> Result<Attempt<Point>> {
        self.page.call(
            "DOM.scrollIntoViewIfNeeded",
            json!({ "objectId": self.object }),
        )?;
        self.call(POINT, &[])
    }
}

impl Drop for Element<'_> {
    fn drop(&mut self) {
        self.page
            .call("Runtime.releaseObject", json!({ "objectId": self.object }))
            .ok();
    }
}

/// Runs `expression` in the isolated world and returns what it made, as a remote object, so
/// an element comes back as a reference. Makes a new world when navigation destroyed the old
/// one.
pub(crate) fn evaluate_handle(page: &Page<'_>, expression: &str) -> Result<Value> {
    let run = |context: i64| {
        page.call(
            "Runtime.evaluate",
            json!({ "expression": expression, "contextId": context }),
        )
    };
    let reply = match run(page.world()?) {
        Err(Error::Protocol { message, .. }) if message.contains("context") => {
            page.world.set(None);
            run(page.world()?)?
        }
        other => other?,
    };
    result_of(reply)
}

/// The `result` of a `Runtime` reply, or what the script threw.
fn result_of(mut reply: Value) -> Result<Value> {
    if let Some(exception) = reply.get("exceptionDetails") {
        let description = exception
            .pointer("/exception/description")
            .or_else(|| exception.get("text"))
            .and_then(Value::as_str)
            .and_then(|description| description.lines().next())
            .unwrap_or("script threw");
        return Err(Error::Page(description.to_owned()));
    }
    Ok(reply.get_mut("result").map_or(Value::Null, Value::take))
}
