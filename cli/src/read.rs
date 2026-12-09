//! Commands that read the page: `snapshot`, `get text|html|value|attr` and `is`.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::commands::{Context, Output};
use crate::element;
use crate::failure::Result;
use crate::frame::{Frame, Scope};
use crate::input::Point;
use crate::snapshot::{self, Labelled, MAX_CHARS};
use crate::target::{self, Element, Target, lost};

/// Commands that read what is on the page.
#[derive(Subcommand)]
pub(crate) enum ReadCommand {
    /// Print the page as text, iframes included, with a ref such as @e12kqv on every element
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
    /// One of its attributes; prints nothing when it has none.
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
            let element = target::find(frame, &Target::parse(target)?)?;
            let state = element::state(frame, &element)?;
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

/// Text, values and styles come from an isolated world: the page cannot see the script that
/// reads them. HTML, attributes, counts and boxes come from the DOM domain without any script.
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
    } else {
        let element = target::find(frame, &target)?;
        let value = match what {
            GetElement::Text { .. } => frame.call_on(element.node, TEXT, &[]),
            GetElement::Html { .. } => frame.call_on(element.node, HTML, &[]),
            GetElement::Value { .. } => frame.call_on(element.node, VALUE, &[]),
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
    Ok(Output {
        text: shown(&value),
        json: json!({"target": name, "value": value}),
    })
}

/// How many elements match `selector` in the frame.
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

/// The element's border box in the tab's viewport, or null when it has none.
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

/// A value as text: a string as it is, a number without a needless `.0`, an object one
/// `key: value` line per field, a box's as x, y, width and height, and null as nothing.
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

/// The value of the attribute `name` in a `DOM.describeNode` reply; null when it has none.
fn attribute(described: &Value, name: &str) -> Value {
    let pairs = described
        .pointer("/node/attributes")
        .and_then(Value::as_array);
    let mut pairs = pairs.into_iter().flat_map(|pairs| pairs.chunks(2));
    let pair = pairs.find(|pair| pair.first().and_then(Value::as_str) == Some(name));
    pair.and_then(|pair| pair.get(1).cloned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::failure::{Code, Failure};
    use crate::testing::{Session, run};

    #[test]
    fn elements_read_by_selector_and_ref() {
        let session = Session::open(concat!(
            "<p id=intro class='lead big'>Hello <b>there</b></p>",
            "<input id=name value=Ada><input type=checkbox id=tick checked>",
            "<button disabled>Off</button><button style=visibility:hidden>Ghost</button>",
            "<input type=checkbox id=styled checked disabled style=display:none>",
            "<div id=box style='position:absolute;left:10px;top:20px;width:30px;height:40px'></div>",
        ));
        let run = |words: &[&str]| Ok::<_, Failure>(run(&session.context, words)?.json);
        let value = |words: &[&str]| run(words).map(|json| json["value"].clone());
        assert_eq!(value(&["get", "text", "#intro"]).unwrap(), "Hello there");
        assert_eq!(value(&["get", "html", "p"]).unwrap(), "Hello <b>there</b>");
        assert_eq!(value(&["get", "value", "#name"]).unwrap(), "Ada");
        assert_eq!(value(&["get", "attr", "p", "class"]).unwrap(), "lead big");
        assert!(value(&["get", "attr", "p", "title"]).unwrap().is_null());
        let failed = |words: &[&str]| value(words).unwrap_err().code;
        assert_eq!(failed(&["get", "text", "main"]), Code::NotFound);
        assert_eq!(failed(&["get", "text", "p["]), Code::Usage);
        assert_eq!(value(&["get", "count", "input"]).unwrap(), 3);
        assert_eq!(value(&["get", "count", "main"]).unwrap(), 0);
        assert_eq!(failed(&["get", "count", "p["]), Code::Usage);
        let corner = run(&["get", "box", "#box"]).unwrap();
        let sides = json!({"x": 10.0, "y": 20.0, "width": 30.0, "height": 40.0});
        assert_eq!(corner["value"], sides);
        let text = crate::testing::run(&session.context, &["get", "box", "#box"]);
        let text = text.unwrap().text;
        assert_eq!(text, "x: 10\ny: 20\nwidth: 30\nheight: 40");
        assert!(
            value(&["get", "box", "#styled"]).unwrap().is_null(),
            "no box"
        );
        let named = value(&["get", "styles", "#box", "width", "position"]).unwrap();
        assert_eq!(named, json!({"width": "30px", "position": "absolute"}));
        let every = value(&["get", "styles", "#box"]).unwrap();
        assert!(every.as_object().unwrap().len() > 100, "{every}");

        let refs = run(&["snapshot", "-i"]).unwrap()["refs"].clone();
        assert_eq!(refs[2]["name"], "Off");
        let off = refs[2]["ref"].as_str().unwrap();
        assert_eq!(value(&["get", "count", off]).unwrap(), 1);
        let answers = [
            ("enabled", off, false),
            ("visible", off, true),
            ("visible", "button + button", false),
            ("checked", "#tick", true),
            ("checked", "#name", false),
            ("checked", "#styled", true),
            ("enabled", "#styled", false),
        ];
        for (what, target, expected) in answers {
            let answer = value(&["is", what, target]).unwrap();
            assert_eq!(answer, expected, "is {what} {target}");
        }
    }
}
