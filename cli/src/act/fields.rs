//! Choosing options in a `<select>` and giving a file input its files.

use std::cmp::Ordering;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use super::perform::{focus, keeps_focus};
use super::ready::{Use, ready};
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::Hand;
use crate::target::{Element, lost};

/// A `<select>`'s options, the chosen one and whether it takes several; null for another
/// element.
const OPTIONS: &str = "function () {
  if (this.localName !== 'select') return null;
  const options = [...this.options].map((option) => ({ value: option.value, label: option.label.trim(), disabled: option.disabled }));
  return { multiple: this.multiple, index: this.selectedIndex, options };
}";

/// Chooses the options at `indexes` in a `<select multiple>` and fires `input` and `change`.
const CHOOSE: &str = "function (indexes) {
  [...this.options].forEach((option, index) => { option.selected = indexes.includes(index); });
  this.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
  this.dispatchEvent(new Event('change', { bubbles: true }));
}";

#[derive(Deserialize)]
struct Choices {
    multiple: bool,
    index: i64,
    options: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    value: String,
    label: String,
    disabled: bool,
}

/// Chooses options by value or label. A single `<select>` is focused and moved with the arrow
/// keys, as a person does, so the page sees trusted `input` and `change` events. A
/// `<select multiple>` is set from an isolated world and fires untrusted events, as
/// Playwright's does.
pub(super) fn select(
    frame: &mut Frame,
    hand: &mut Hand,
    element: &Element,
    values: &[String],
) -> Result<Value> {
    ready(frame, hand, element, Use::Choose)?;
    let choices = options(frame, element)?;
    let wanted = values
        .iter()
        .map(|value| index_of(&choices, value, element))
        .collect::<Result<Vec<_>>>()?;
    let labels: Vec<&str> = wanted
        .iter()
        .filter_map(|index| choices.options.get(*index))
        .map(|choice| choice.label.as_str())
        .collect();
    match (choices.multiple, wanted.as_slice()) {
        (true, _) => {
            frame
                .call_on(element.node, CHOOSE, &[json!({"value": wanted})])
                .map_err(|failure| lost(element, failure))?;
        }
        (false, [index]) => arrow_to(frame, hand, element, *index)?,
        (false, _) => {
            return Err(Failure::new(
                Code::NotEditable,
                format!("{} takes one option", element.name),
            ));
        }
    }
    Ok(json!({"chosen": labels}))
}

fn options(frame: &mut Frame, element: &Element) -> Result<Choices> {
    let options = frame
        .call_on(element.node, OPTIONS, &[])
        .map_err(|failure| lost(element, failure))?;
    if options.is_null() {
        return Err(Failure::new(
            Code::NotEditable,
            format!("{} is not a <select>", element.name),
        ));
    }
    serde_json::from_value(options)
        .map_err(|error| Failure::new(Code::Protocol, format!("select options: {error}")))
}

/// The option whose value, or else label, is `value`; one a person could choose.
fn index_of(choices: &Choices, value: &str, element: &Element) -> Result<usize> {
    let options = &choices.options;
    let index = options
        .iter()
        .position(|choice| choice.value == value)
        .or_else(|| {
            options
                .iter()
                .position(|choice| choice.label == value.trim())
        })
        .ok_or_else(|| {
            Failure::new(
                Code::NotFound,
                format!("{} has no option {value:?}", element.name),
            )
        })?;
    if options.get(index).is_some_and(|choice| choice.disabled) {
        return Err(Failure::new(
            Code::NotEditable,
            format!("{}'s option {value:?} is disabled", element.name),
        ));
    }
    Ok(index)
}

/// Focuses the `<select>` and presses the arrow keys until the option at `index` is chosen.
/// The arrows skip disabled options, as they do for a person.
fn arrow_to(frame: &mut Frame, hand: &mut Hand, element: &Element, index: usize) -> Result<()> {
    focus(frame, element)?;
    keeps_focus(frame, element)?;
    let target = i64::try_from(index).unwrap_or(i64::MAX);
    let steps = options(frame, element)?.options.len();
    for _ in 0..=steps {
        let key = match options(frame, element)?.index.cmp(&target) {
            Ordering::Equal => return Ok(()),
            Ordering::Less => "ArrowDown",
            Ordering::Greater => "ArrowUp",
        };
        hand.press(frame, key)?;
    }
    Err(Failure::maybe_ran(
        Code::NotEditable,
        format!(
            "the arrow keys did not reach the option in {}",
            element.name
        ),
    ))
}

/// Gives a file input its files without opening a file picker.
pub(super) fn upload(frame: &mut Frame, element: &Element, paths: &[PathBuf]) -> Result<Value> {
    let described = frame.call("DOM.describeNode", json!({"backendNodeId": element.node}))?;
    let tag = described.pointer("/node/localName").and_then(Value::as_str);
    let attributes: Vec<&str> = described
        .pointer("/node/attributes")
        .and_then(Value::as_array)
        .map_or_default(|attributes| attributes.iter().filter_map(Value::as_str).collect());
    let file_input = tag == Some("input")
        && attributes
            .chunks(2)
            .any(|pair| matches!(pair, ["type", kind] if kind.eq_ignore_ascii_case("file")));
    if !file_input {
        return Err(Failure::new(
            Code::NotEditable,
            format!("{} is not an <input type=file>", element.name),
        ));
    }
    let files = paths
        .iter()
        .map(|path| {
            path.canonicalize()
                .map_err(|error| Failure::new(Code::Io, format!("{}: {error}", path.display())))
        })
        .collect::<Result<Vec<_>>>()?;
    frame
        .call(
            "DOM.setFileInputFiles",
            json!({"files": files, "backendNodeId": element.node}),
        )
        .map_err(|failure| lost(element, failure))?;
    Ok(json!({"files": files}))
}
