//! What the accessibility tree and layout say about one element, read without page script.

use serde_json::{Value, json};

use crate::failure::{Code, Result};
use crate::frame::Frame;
use crate::target::{Element, lost};

/// Where an element is, in CSS pixels from the top left of the frame's viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl Rect {
    /// The middle of the box.
    pub(crate) fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub(crate) fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }
}

/// An element's accessibility node and border box as they are now.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct State {
    /// The border box; `None` when it has none, as with `display: none`.
    pub(crate) rect: Option<Rect>,
    pub(crate) role: String,
    ignored_because: Vec<String>,
    properties: Vec<(String, Value)>,
}

impl State {
    /// Rendered with a box of some size. `visibility: hidden`, `display: none` and closed
    /// `<details>` content are not; `opacity: 0` is, as in Playwright.
    pub(crate) fn visible(&self) -> bool {
        let unrendered = self
            .ignored_because
            .iter()
            .any(|reason| reason == "notRendered" || reason == "notVisible");
        !unrendered && self.rect.is_some_and(|rect| !rect.is_empty())
    }

    /// Disabled by its own attribute, a disabled `<fieldset>` or `aria-disabled`.
    pub(crate) fn disabled(&self) -> bool {
        self.is("disabled")
    }

    /// A checkbox, radio, switch or `aria-checked` element that is ticked.
    pub(crate) fn checked(&self) -> bool {
        self.is("checked")
    }

    /// `true`, `false` or `mixed` for elements that can be checked; `None` for the rest.
    pub(crate) fn checkable(&self) -> Option<&str> {
        self.property("checked").and_then(Value::as_str)
    }

    /// Holds text a user can type into: a text field, a textarea or `contenteditable`.
    pub(crate) fn editable(&self) -> bool {
        self.property("editable").is_some()
    }

    pub(crate) fn readonly(&self) -> bool {
        self.is("readonly")
    }

    fn property(&self, name: &str) -> Option<&Value> {
        self.properties
            .iter()
            .find(|(property, _)| property == name)
            .map(|(_, value)| value)
    }

    fn is(&self, name: &str) -> bool {
        self.property(name)
            .is_some_and(|value| value == &json!(true) || value == &json!("true"))
    }
}

/// Whether a form control is checked and disabled, for an element the accessibility tree
/// leaves out, such as a hidden checkbox behind a styled label.
const NATIVE: &str = "function () {
  const checkable = ['checkbox', 'radio'].includes(this.type) && typeof this.checked === 'boolean';
  const checked = checkable ? (this.indeterminate ? 'mixed' : String(this.checked)) : null;
  return { checked, disabled: this.matches(':disabled') };
}";

/// The element's state, from `Accessibility.getPartialAXTree` and `DOM.getBoxModel`. For an
/// element the tree leaves out, which then reports no states, `checked` and `disabled` come
/// from the element itself, read in an isolated world.
pub(crate) fn state(frame: &mut Frame, element: &Element) -> Result<State> {
    let tree = frame
        .call(
            "Accessibility.getPartialAXTree",
            json!({"backendNodeId": element.node, "fetchRelatives": false}),
        )
        .map_err(|failure| lost(element, failure))?;
    let node = tree.pointer("/nodes/0").cloned().unwrap_or(Value::Null);
    let mut properties = named(&node, "properties");
    if node.get("ignored") == Some(&Value::Bool(true)) {
        let native = frame
            .call_on(element.node, NATIVE, &[])
            .map_err(|failure| lost(element, failure))?;
        properties.extend(
            ["checked", "disabled"]
                .into_iter()
                .filter_map(|name| Some((name.to_owned(), native.get(name)?.clone())))
                .filter(|(_, value)| !value.is_null()),
        );
    }
    Ok(State {
        rect: border(frame, element)?,
        role: node
            .pointer("/role/value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        ignored_because: named(&node, "ignoredReasons")
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
        properties,
    })
}

/// The `name` and `value` of each entry in one of an accessibility node's lists.
fn named(node: &Value, list: &str) -> Vec<(String, Value)> {
    let entries = node.get(list).and_then(Value::as_array);
    entries
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry.get("name")?.as_str()?.to_owned();
            let value = entry
                .pointer("/value/value")
                .cloned()
                .unwrap_or(Value::Null);
            Some((name, value))
        })
        .collect()
}

/// The element's border box, or `None` when it has no box.
pub(crate) fn border(frame: &mut Frame, element: &Element) -> Result<Option<Rect>> {
    let model = match frame.call("DOM.getBoxModel", json!({"backendNodeId": element.node})) {
        Ok(model) => model,
        Err(failure) => {
            let failure = lost(element, failure);
            return if failure.code == Code::Hidden {
                Ok(None)
            } else {
                Err(failure)
            };
        }
    };
    let quad: Vec<f64> = model
        .pointer("/model/border")
        .and_then(Value::as_array)
        .map_or_default(|quad| quad.iter().filter_map(Value::as_f64).collect());
    Ok(bounds(&quad))
}

/// The rectangle around a quad of four corner points.
pub(crate) fn bounds(quad: &[f64]) -> Option<Rect> {
    if quad.len() != 8 {
        return None;
    }
    let (x, width) = span(quad.iter().step_by(2));
    let (y, height) = span(quad.iter().skip(1).step_by(2));
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn span<'q>(values: impl Iterator<Item = &'q f64> + Clone) -> (f64, f64) {
    let low = values.clone().copied().fold(f64::INFINITY, f64::min);
    let high = values.copied().fold(f64::NEG_INFINITY, f64::max);
    (low, high - low)
}

#[cfg(test)]
mod tests {
    use super::{Rect, bounds};

    #[test]
    fn a_box_spans_its_quad() {
        let rect = bounds(&[10.0, 20.0, 50.0, 20.0, 50.0, 30.0, 10.0, 30.0]).unwrap();
        assert_eq!(
            rect,
            Rect {
                x: 10.0,
                y: 20.0,
                width: 40.0,
                height: 10.0
            }
        );
        assert_eq!(rect.center(), (30.0, 25.0));
        assert_eq!(bounds(&[1.0, 2.0]), None);
    }
}
