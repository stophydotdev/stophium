//! What the accessibility tree and layout say about one element, read without page script.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::target::{Element, lost};

/// A box in CSS pixels: an element's, from the top left of its frame's viewport, or the
/// viewport's, from the top left of the page, as `Page.getLayoutMetrics` names its fields.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub(crate) struct Rect {
    #[serde(rename = "pageX")]
    pub(crate) x: f64,
    #[serde(rename = "pageY")]
    pub(crate) y: f64,
    #[serde(rename = "clientWidth")]
    pub(crate) width: f64,
    #[serde(rename = "clientHeight")]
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

/// The viewport in an answer to `Page.getLayoutMetrics`.
pub(crate) fn viewport_of(metrics: Value) -> Result<Rect> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Metrics {
        css_layout_viewport: Rect,
    }
    let metrics: Metrics = serde_json::from_value(metrics)
        .map_err(|error| Failure::new(Code::Protocol, format!("Page.getLayoutMetrics: {error}")))?;
    Ok(metrics.css_layout_viewport)
}

/// An element's accessibility node and border box as they are now.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct State {
    /// The border box; `None` when it has none, as with `display: none`.
    pub(crate) rect: Option<Rect>,
    pub(crate) role: String,
    unrendered: bool,
    properties: Map<String, Value>,
}

impl State {
    /// Rendered with a box of some size. `visibility: hidden`, `display: none` and closed
    /// `<details>` content are not; `opacity: 0` is, as in Playwright.
    pub(crate) fn visible(&self) -> bool {
        !self.unrendered && self.rect.is_some_and(|rect| !rect.is_empty())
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
        self.properties.get("checked")?.as_str()
    }

    /// Holds text a user can type into: a text field, a textarea or `contenteditable`.
    pub(crate) fn editable(&self) -> bool {
        self.properties.contains_key("editable")
    }

    pub(crate) fn readonly(&self) -> bool {
        self.is("readonly")
    }

    /// Shows its popup or the part it can hide, as an open `<select>` or menu button does.
    pub(crate) fn expanded(&self) -> bool {
        self.is("expanded")
    }

    fn is(&self, name: &str) -> bool {
        self.properties
            .get(name)
            .is_some_and(|value| *value == true || *value == "true")
    }
}

/// Whether a form control is checked and disabled, for an element the accessibility tree
/// leaves out, such as a hidden checkbox behind a styled label.
const NATIVE: &str = "function () {
  const checkable = ['checkbox', 'radio'].includes(this.type) && typeof this.checked === 'boolean';
  const checked = checkable ? (this.indeterminate ? 'mixed' : String(this.checked)) : null;
  return { checked, disabled: this.matches(':disabled') };
}";

/// The element's state, from `Accessibility.getPartialAXTree` and `DOM.getBoxModel`, asked
/// together. For an element the tree leaves out, which then reports no states, `checked` and
/// `disabled` come from the element itself, read in an isolated world.
pub(crate) fn state(frame: &mut Frame, element: &Element) -> Result<State> {
    let [tree, model] = match primed(frame, element) {
        Some([tree, model, _]) => [tree, model],
        None => frame.together([tree_call(element), box_call(element)])?,
    };
    state_from(frame, element, tree, model)
}

/// The element's state, the viewport its box is given in and the device pixels per CSS pixel
/// of the frame's process, asked together.
pub(crate) fn placed(frame: &mut Frame, element: &Element) -> Result<(State, Rect, f64)> {
    let metrics = ("Page.getLayoutMetrics", json!({}));
    let [tree, model, metrics] = match primed(frame, element) {
        Some(primed) => primed,
        None => frame.together([tree_call(element), box_call(element), metrics])?,
    };
    let state = state_from(frame, element, tree, model)?;
    let metrics = metrics?;
    let ratio = crate::input::ratio_of(&metrics);
    Ok((state, viewport_of(metrics)?, ratio))
}

/// The first element `selector` matches in the frame and its state; `None` when nothing
/// matches.
pub(crate) fn state_of_first(
    frame: &mut Frame,
    selector: &str,
) -> Result<Option<(Element, State)>> {
    let Some(node) = frame.query(selector)? else {
        return Ok(None);
    };
    let element = Element {
        node,
        name: selector.to_owned(),
    };
    let state = state(frame, &element)?;
    Ok(Some((element, state)))
}

/// The answers to [`tree_call`], [`box_call`] and `Page.getLayoutMetrics` that
/// [`crate::target::find_placing`] read for the element, once.
fn primed(frame: &mut Frame, element: &Element) -> Option<[Result<Value>; 3]> {
    let (node, primed) = frame.primed.take()?;
    (node == element.node).then_some(primed)
}

pub(crate) fn tree_call(element: &Element) -> (&'static str, Value) {
    let params = json!({"backendNodeId": element.node, "fetchRelatives": false});
    ("Accessibility.getPartialAXTree", params)
}

pub(crate) fn box_call(element: &Element) -> (&'static str, Value) {
    ("DOM.getBoxModel", json!({"backendNodeId": element.node}))
}

/// The element's state from the answers to [`tree_call`] and [`box_call`].
fn state_from(
    frame: &mut Frame,
    element: &Element,
    tree: Result<Value>,
    model: Result<Value>,
) -> Result<State> {
    let node = tree
        .map_err(|failure| lost(element, failure))?
        .pointer("/nodes/0")
        .cloned()
        .unwrap_or_default();
    let named = |list: &str| -> Map<String, Value> {
        let entries = node
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        let pair = |entry: &Value| {
            Some((
                entry.get("name")?.as_str()?.to_owned(),
                entry.pointer("/value/value").cloned().unwrap_or_default(),
            ))
        };
        entries.filter_map(pair).collect()
    };
    let mut properties = named("properties");
    if node.get("ignored") == Some(&Value::Bool(true)) {
        let native = frame
            .call_on(element.node, NATIVE, &[])
            .map_err(|failure| lost(element, failure))?;
        let found = ["checked", "disabled"].map(|name| {
            (
                name.to_owned(),
                native.get(name).cloned().unwrap_or_default(),
            )
        });
        properties.extend(found.into_iter().filter(|(_, value)| !value.is_null()));
    }
    let ignored = named("ignoredReasons");
    Ok(State {
        rect: border_of(element, model)?,
        role: node
            .pointer("/role/value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        unrendered: ignored.contains_key("notRendered") || ignored.contains_key("notVisible"),
        properties,
    })
}

/// The element's border box, or `None` when it has no box.
pub(crate) fn border(frame: &mut Frame, element: &Element) -> Result<Option<Rect>> {
    let (method, params) = box_call(element);
    border_of(element, frame.call(method, params))
}

/// The border box in the answer to [`box_call`], or `None` when the element has no box.
pub(crate) fn border_of(element: &Element, model: Result<Value>) -> Result<Option<Rect>> {
    let model = match model {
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
    let span = |start| {
        let values = quad.iter().skip(start).step_by(2).copied();
        let low = values.clone().fold(f64::INFINITY, f64::min);
        (low, values.fold(f64::NEG_INFINITY, f64::max) - low)
    };
    let ((x, width), (y, height)) = (span(0), span(1));
    Some(Rect {
        x,
        y,
        width,
        height,
    })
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
