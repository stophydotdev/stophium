#[cfg(test)]
mod tests;

use clap::Subcommand;
use serde_json::{Value, json};

use crate::cdp::element;
use crate::cdp::frame::Frame;
use crate::cdp::input::Point;
use crate::cdp::target::{self, Element, Target, lost};
use crate::cdp::unknown;
use crate::cli::commands::{Context, Output};
use crate::cli::scope::Scope;
use crate::cli::snapshot::{self, Labelled, MAX_CHARS};
use crate::failure::Result;

/// Commands that read what is on the page.
#[derive(Subcommand)]
pub(crate) enum ReadCommand {
    /// Print the page as text, iframes included, with a ref such as @12kqv on every element
    /// you can act on.
    Snapshot {
        /// Only elements with a ref, one per line.
        #[arg(short, long)]
        interactive: bool,
        /// The most characters of element lines; the rest are cut and counted.
        #[arg(long, default_value_t = MAX_CHARS)]
        max_chars: usize,
    },
    /// Print whether an element is visible, enabled or checked, as true or false.
    Is {
        #[command(subcommand)]
        what: Is,
    },
}

/// What `get` reads from an element, named by a ref or a CSS selector.
#[derive(Subcommand)]
pub(crate) enum GetElement {
    /// Its rendered text.
    Text { target: String },
    /// The HTML inside it.
    Html { target: String },
    /// The value of an input, textarea or select.
    Value { target: String },
    /// One of its attributes, printed as JSON: a string, or `null` when it has none.
    Attr { target: String, name: String },
    /// How many elements match a CSS selector in the frame; a ref counts as one.
    Count { target: String },
    /// Its border box in the tab's viewport, in CSS pixels: x, y, width and height. Prints
    /// nothing when it has no box.
    Box { target: String },
    /// The computed value of each CSS property named, or of every property.
    Styles {
        target: String,
        properties: Vec<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum Is {
    Visible { target: String },
    Enabled { target: String },
    Checked { target: String },
}

pub(crate) fn run(context: &Context, command: ReadCommand) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let frame = &mut scope.frame;
    let output = match command {
        ReadCommand::Snapshot {
            interactive,
            max_chars,
        } => {
            let rendered = snapshot::take(frame, interactive, max_chars)?;
            let refs: Vec<Value> = rendered.refs.iter().map(Labelled::json).collect();
            let tab = scope.tab.short_id();
            Output {
                json: json!({"tab": tab, "snapshot": rendered.text, "refs": refs}),
                text: rendered.text,
            }
        }
        ReadCommand::Is { what } => {
            let (Is::Visible { target } | Is::Enabled { target } | Is::Checked { target }) = &what;
            let (element, state) = match Target::parse(target)? {
                Target::Css(selector) => element::state_of_first(frame, &selector)?
                    .ok_or_else(|| target::unmatched(&selector))?,
                reference @ Target::Ref(_) => {
                    let element = target::find(frame, &reference)?;
                    let state = element::state(frame, &element)?;
                    (element, state)
                }
            };
            let answer = match what {
                Is::Visible { .. } => state.visible(),
                Is::Enabled { .. } => !state.disabled(),
                Is::Checked { .. } => state.checked(),
            };
            Output {
                text: answer.to_string(),
                json: json!({"target": element.name, "value": answer}),
            }
        }
    };
    scope.save(context)?;
    Ok(output)
}

const TEXT: &str = "function () { return this.innerText ?? this.textContent; }";
const HTML: &str = "function () { return this.innerHTML; }";
const VALUE: &str = "function () { return this.value ?? null; }";
const STYLES: &str = "function (names) {
  const style = getComputedStyle(this);
  const shown = names.length ? names : Array.from(style);
  return Object.fromEntries(shown.map(name => [name, style.getPropertyValue(name)]));
}";

pub(crate) fn get(context: &Context, what: &GetElement) -> Result<Output> {
    let (GetElement::Text { target }
    | GetElement::Html { target }
    | GetElement::Value { target }
    | GetElement::Attr { target, .. }
    | GetElement::Count { target }
    | GetElement::Box { target }
    | GetElement::Styles { target, .. }) = what;
    let mut scope = Scope::open(context)?;
    let frame = &mut scope.frame;
    let target = Target::parse(target)?;
    let (name, value) = if let (GetElement::Count { .. }, Target::Css(selector)) = (what, &target) {
        (selector.clone(), json!(count(frame, selector)?))
    } else if let (Some((function, arguments)), Target::Css(selector)) = (script(what), &target) {
        let value = match readable(what) {
            Some(read) => read_first(frame, selector, read, function)?,
            None => frame.call_on_first(selector, function, &arguments)?,
        };
        (
            selector.clone(),
            value.ok_or_else(|| target::unmatched(selector))?,
        )
    } else {
        let element = target::find(frame, &target)?;
        let value = match what {
            GetElement::Text { .. } => read(frame, element.node, "text", TEXT),
            GetElement::Html { .. } => read(frame, element.node, "html", HTML),
            GetElement::Value { .. } => read(frame, element.node, "value", VALUE),
            GetElement::Attr { name, .. } => {
                let node = json!({"backendNodeId": element.node});
                let described = frame.call("DOM.describeNode", node);
                described.map(|described| attribute(&described, name))
            }
            GetElement::Count { .. } => Ok(json!(1)),
            GetElement::Box { .. } => in_view(frame, &element),
            GetElement::Styles { properties, .. } => {
                frame.call_on(element.node, STYLES, &[json!({"value": properties})])
            }
        };
        (
            element.name.clone(),
            value.map_err(|failure| lost(&element, failure))?,
        )
    };
    scope.save(context)?;
    let text = if matches!(what, GetElement::Attr { .. }) {
        value.to_string()
    } else {
        shown(&value)
    };
    Ok(Output::new(text, json!({"target": name, "value": value})))
}

fn readable(what: &GetElement) -> Option<&'static str> {
    match what {
        GetElement::Text { .. } => Some("text"),
        GetElement::Html { .. } => Some("html"),
        GetElement::Value { .. } => Some("value"),
        GetElement::Attr { .. }
        | GetElement::Count { .. }
        | GetElement::Box { .. }
        | GetElement::Styles { .. } => None,
    }
}

fn read(frame: &mut Frame, node: u64, what: &str, function: &str) -> Result<Value> {
    match frame.read_node(json!({"backendNodeId": node}), what) {
        Ok(Some((_, Some(value)))) => Ok(value),
        Err(failure) if !unknown(&failure) => Err(failure),
        _ => frame.call_on(node, function, &[]),
    }
}

fn read_first(
    frame: &mut Frame,
    selector: &str,
    what: &str,
    function: &str,
) -> Result<Option<Value>> {
    match frame.read_node(frame.first(selector), what) {
        Ok(None) => Ok(None),
        Ok(Some((_, Some(value)))) => Ok(Some(value)),
        Ok(Some((node, None))) => frame.call_on(node, function, &[]).map(Some),
        Err(failure) if unknown(&failure) => frame.call_on_first(selector, function, &[]),
        Err(failure) => Err(target::invalid(selector, failure)),
    }
}

fn script(what: &GetElement) -> Option<(&'static str, Vec<Value>)> {
    match what {
        GetElement::Text { .. } => Some((TEXT, Vec::new())),
        GetElement::Html { .. } => Some((HTML, Vec::new())),
        GetElement::Value { .. } => Some((VALUE, Vec::new())),
        GetElement::Styles { properties, .. } => Some((STYLES, vec![json!({"value": properties})])),
        GetElement::Attr { .. } | GetElement::Count { .. } | GetElement::Box { .. } => None,
    }
}

fn count(frame: &mut Frame, selector: &str) -> Result<usize> {
    let root = frame.document()?;
    let query = json!({"nodeId": root, "selector": selector});
    let found = frame.call("DOM.querySelectorAll", query);
    let found = found.map_err(|failure| target::invalid(selector, failure))?;
    Ok(found
        .get("nodeIds")
        .and_then(Value::as_array)
        .map_or(0, Vec::len))
}

fn in_view(frame: &mut Frame, element: &Element) -> Result<Value> {
    let Some(rect) = element::border(frame, element)? else {
        return Ok(Value::Null);
    };
    let corner = frame.in_tab(Point {
        x: rect.x,
        y: rect.y,
    })?;
    Ok(json!({"x": corner.x, "y": corner.y, "width": rect.width, "height": rect.height}))
}

fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Number(number) => number.as_f64().map_or_default(|number| number.to_string()),
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            let corner = ["x", "y", "width", "height"];
            fields.sort_by_key(|(key, _)| corner.iter().position(|side| side == key));
            let line = |(key, field): (&String, &Value)| format!("{key}: {}", shown(field));
            fields.into_iter().map(line).collect::<Vec<_>>().join("\n")
        }
        Value::Bool(_) | Value::Array(_) => value.to_string(),
    }
}

fn attribute(described: &Value, name: &str) -> Value {
    let pairs = described
        .pointer("/node/attributes")
        .and_then(Value::as_array);
    let mut pairs = pairs.into_iter().flat_map(|pairs| pairs.chunks(2));
    let pair = pairs.find(|pair| pair.first().and_then(Value::as_str) == Some(name));
    pair.and_then(|pair| pair.get(1).cloned())
        .unwrap_or_default()
}
