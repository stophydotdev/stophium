//! Choosing options in a `<select>` and giving a file input its files.

use std::cmp::Ordering;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use super::focus::{focus, keeps_focus};
use super::perform::{Detail, refocus};
use super::ready::{Use, ready};
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::Hand;
use crate::target::{Element, lost};

const FILE_INPUT: &str =
    "function () { return this.localName === 'input' && this.type === 'file'; }";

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
) -> Result<Option<Detail>> {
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
            let chosen = frame.call_on(element.node, CHOOSE, &[json!({"value": wanted})]);
            chosen.map_err(|failure| lost(element, failure))?;
        }
        (false, [index]) => arrow_to(frame, hand, element, *index)?,
        (false, _) => {
            let message = format!("{} takes one option", element.name);
            return Err(Failure::new(Code::NotEditable, message));
        }
    }
    Ok(Some(("chosen", json!(labels))))
}

fn options(frame: &mut Frame, element: &Element) -> Result<Choices> {
    let options = frame.call_on(element.node, OPTIONS, &[]);
    let options = options.map_err(|failure| lost(element, failure))?;
    if options.is_null() {
        let message = format!("{} is not a <select>", element.name);
        return Err(Failure::new(Code::NotEditable, message));
    }
    serde_json::from_value(options)
        .map_err(|error| Failure::new(Code::Protocol, format!("select options: {error}")))
}

/// The option whose value, or else label, is `value`; one a person could choose.
fn index_of(choices: &Choices, value: &str, element: &Element) -> Result<usize> {
    let options = &choices.options;
    let by_value = options.iter().position(|choice| choice.value == value);
    let found = by_value.or_else(|| {
        options
            .iter()
            .position(|choice| choice.label == value.trim())
    });
    let name = &element.name;
    match found {
        None => Err(Failure::new(
            Code::NotFound,
            format!("{name} has no option {value:?}"),
        )),
        Some(index) if options.get(index).is_some_and(|choice| choice.disabled) => {
            let message = format!("{name}'s option {value:?} is disabled");
            Err(Failure::new(Code::NotEditable, message))
        }
        Some(index) => Ok(index),
    }
}

/// Focuses the `<select>` and presses the arrow keys until the option at `index` is chosen.
/// The arrows skip disabled options, as they do for a person. A list an earlier click opened is
/// closed with Escape first, which keeps the chosen option: inside the open list the arrows
/// move only a highlight, which the next click elsewhere would choose.
fn arrow_to(frame: &mut Frame, hand: &mut Hand, element: &Element, index: usize) -> Result<()> {
    focus(frame, element)?;
    keeps_focus(frame, element).map_err(refocus)?;
    if element::state(frame, element)?.expanded() {
        hand.press(frame, "Escape")?;
    }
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
    let message = format!(
        "the arrow keys did not reach the option in {}",
        element.name
    );
    Err(Failure::maybe_ran(Code::NotEditable, message))
}

/// Gives a file input its files without opening a file picker.
pub(super) fn upload(
    frame: &mut Frame,
    element: &Element,
    paths: &[PathBuf],
) -> Result<Option<Detail>> {
    let file_input = frame.call_on(element.node, FILE_INPUT, &[]);
    if file_input.map_err(|failure| lost(element, failure))? != Value::Bool(true) {
        let message = format!("{} is not an <input type=file>", element.name);
        return Err(Failure::new(Code::NotEditable, message));
    }
    let files = paths
        .iter()
        .map(|path| {
            path.canonicalize()
                .map_err(|error| Failure::io(path, error))
        })
        .collect::<Result<Vec<_>>>()?;
    let given = json!({"files": files, "backendNodeId": element.node});
    frame
        .call("DOM.setFileInputFiles", given)
        .map_err(|failure| lost(element, failure))?;
    Ok(Some(("files", json!(files))))
}
