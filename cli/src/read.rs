//! Commands that read the page: `snapshot`, `get text|html|value|attr` and `is`.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::commands::{Context, Output};
use crate::element;
use crate::failure::Result;
use crate::frame::Scope;
use crate::snapshot::{self, Labelled, MAX_CHARS};
use crate::target::{self, Target, lost};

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

/// Text and values come from an isolated world: the page cannot see the script that reads
/// them. HTML and attributes come from the DOM domain without any script.
pub(crate) fn get(context: &Context, what: &GetElement) -> Result<Output> {
    let (GetElement::Text { target }
    | GetElement::Html { target }
    | GetElement::Value { target }
    | GetElement::Attr { target, .. }) = what;
    let mut scope = Scope::open(context)?;
    let frame = &mut scope.frame;
    let element = target::find(frame, &Target::parse(target)?)?;
    let value = match what {
        GetElement::Text { .. } => frame.call_on(element.node, TEXT, &[]),
        GetElement::Html { .. } => frame.call_on(element.node, HTML, &[]),
        GetElement::Value { .. } => frame.call_on(element.node, VALUE, &[]),
        GetElement::Attr { name, .. } => {
            let described = frame.call("DOM.describeNode", json!({"backendNodeId": element.node}));
            described.map(|described| attribute(&described, name))
        }
    };
    let value = value.map_err(|failure| lost(&element, failure))?;
    scope.save(context)?;
    Ok(Output {
        text: value.as_str().unwrap_or_default().to_owned(),
        json: json!({"target": element.name, "value": value}),
    })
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
    use serde_json::Value;

    use crate::batch::Line;
    use crate::failure::{Code, Result};
    use crate::testing::Session;

    #[test]
    fn elements_read_by_selector_and_ref() {
        let session = Session::open(concat!(
            "<p id=intro class='lead big'>Hello <b>there</b></p>",
            "<input id=name value=Ada><input type=checkbox id=tick checked>",
            "<button disabled>Off</button><button style=visibility:hidden>Ghost</button>",
            "<input type=checkbox id=styled checked disabled style=display:none>",
        ));
        let run = |words: &[&str]| -> Result<Value> {
            let argv: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            let command = Line::parse(&argv)?.command;
            Ok(crate::session_command(command, &session.context)?.json)
        };
        let value = |words: &[&str]| run(words).map(|json| json["value"].clone());
        assert_eq!(value(&["get", "text", "#intro"]).unwrap(), "Hello there");
        assert_eq!(value(&["get", "html", "p"]).unwrap(), "Hello <b>there</b>");
        assert_eq!(value(&["get", "value", "#name"]).unwrap(), "Ada");
        assert_eq!(value(&["get", "attr", "p", "class"]).unwrap(), "lead big");
        assert!(value(&["get", "attr", "p", "title"]).unwrap().is_null());
        let failed = |words: &[&str]| value(words).unwrap_err().code;
        assert_eq!(failed(&["get", "text", "main"]), Code::NotFound);
        assert_eq!(failed(&["get", "text", "p["]), Code::Usage);

        let refs = run(&["snapshot", "-i"]).unwrap()["refs"].clone();
        assert_eq!(refs[2]["name"], "Off");
        let off = refs[2]["ref"].as_str().unwrap();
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
