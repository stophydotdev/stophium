//! Commands that read the page: `snapshot`, `get text|html|value|attr` and `is`.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::commands::{Context, Output};
use crate::element;
use crate::failure::Result;
use crate::frame::Scope;
use crate::snapshot::{self, Options};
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
        #[arg(long, default_value_t = Options::default().max_chars)]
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
    match command {
        ReadCommand::Snapshot {
            interactive,
            max_chars,
        } => snapshot(
            context,
            Options {
                interactive,
                max_chars,
            },
        ),
        ReadCommand::Is { what } => is(context, &what),
    }
}

fn snapshot(context: &Context, options: Options) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let rendered = snapshot::take(&mut scope.frame, options)?;
    scope.save(context)?;
    let refs: Vec<Value> = rendered.refs.iter().map(snapshot::Labelled::json).collect();
    Ok(Output {
        json: json!({"tab": scope.tab.short_id(), "snapshot": rendered.text, "refs": refs}),
        text: rendered.text,
    })
}

/// Text and values come from an isolated world: the page cannot see the script that reads
/// them. HTML and attributes come from the DOM domain without any script.
pub(crate) fn get(context: &Context, what: &GetElement) -> Result<Output> {
    let (target, function) = match what {
        GetElement::Text { target } => (
            target,
            Some("function () { return this.innerText ?? this.textContent; }"),
        ),
        GetElement::Html { target } => (target, Some("function () { return this.innerHTML; }")),
        GetElement::Value { target } => {
            (target, Some("function () { return this.value ?? null; }"))
        }
        GetElement::Attr { target, .. } => (target, None),
    };
    let mut scope = Scope::open(context)?;
    let element = target::find(&mut scope.frame, &Target::parse(target)?)?;
    let value = match (function, what) {
        (Some(function), _) => scope
            .frame
            .call_on(element.node, function, &[])
            .map_err(|failure| lost(&element, failure))?,
        (None, GetElement::Attr { name, .. }) => {
            let described = scope
                .frame
                .call("DOM.describeNode", json!({"backendNodeId": element.node}))
                .map_err(|failure| lost(&element, failure))?;
            attribute(&described, name)
        }
        (None, GetElement::Text { .. } | GetElement::Html { .. } | GetElement::Value { .. }) => {
            Value::Null
        }
    };
    scope.save(context)?;
    Ok(Output {
        text: value.as_str().map_or_else(String::new, str::to_owned),
        json: json!({"target": element.name, "value": value}),
    })
}

fn is(context: &Context, what: &Is) -> Result<Output> {
    let (Is::Visible { target } | Is::Enabled { target } | Is::Checked { target }) = what;
    let mut scope = Scope::open(context)?;
    let element = target::find(&mut scope.frame, &Target::parse(target)?)?;
    let state = element::state(&mut scope.frame, &element)?;
    let answer = match what {
        Is::Visible { .. } => state.visible(),
        Is::Enabled { .. } => !state.disabled(),
        Is::Checked { .. } => state.checked(),
    };
    scope.save(context)?;
    Ok(Output {
        text: answer.to_string(),
        json: json!({"target": element.name, "value": answer}),
    })
}

/// The value of the attribute `name` in a `DOM.describeNode` reply, or null.
fn attribute(described: &Value, name: &str) -> Value {
    described
        .pointer("/node/attributes")
        .and_then(Value::as_array)
        .and_then(|pairs| {
            pairs
                .chunks(2)
                .find(|pair| pair.first().and_then(Value::as_str) == Some(name))
                .and_then(|pair| pair.get(1).cloned())
        })
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::{GetElement, Is, ReadCommand, get, is, run};
    use crate::failure::Code;
    use crate::testing::Session;

    #[test]
    fn elements_read_by_selector_and_ref() {
        let session = Session::open(concat!(
            "<p id=intro class='lead big'>Hello <b>there</b></p>",
            "<input id=name value=Ada><input type=checkbox id=tick checked>",
            "<button disabled>Off</button><button style=visibility:hidden>Ghost</button>",
            "<input type=checkbox id=styled checked disabled style=display:none>",
        ));
        let context = &session.context;
        let read = |what| get(context, &what).map(|output| output.json["value"].clone());
        let target = |text: &str| text.to_owned();
        let text = |selector| GetElement::Text {
            target: target(selector),
        };
        let attr = |name: &str| GetElement::Attr {
            target: target("p"),
            name: name.to_owned(),
        };
        assert_eq!(read(text("#intro")).unwrap(), "Hello there");
        let html = GetElement::Html {
            target: target("p"),
        };
        assert_eq!(read(html).unwrap(), "Hello <b>there</b>");
        let value = GetElement::Value {
            target: target("#name"),
        };
        assert_eq!(read(value).unwrap(), "Ada");
        assert_eq!(read(attr("class")).unwrap(), "lead big");
        assert!(read(attr("title")).unwrap().is_null());
        assert_eq!(read(text("main")).unwrap_err().code, Code::NotFound);
        assert_eq!(read(text("p[")).unwrap_err().code, Code::Usage);

        let snapshot = ReadCommand::Snapshot {
            interactive: true,
            max_chars: 1_000,
        };
        let refs = run(context, snapshot).unwrap().json["refs"].clone();
        let off = refs[2]["ref"].as_str().unwrap();
        assert_eq!(refs[2]["name"], "Off");
        let answer = |what| is(context, &what).unwrap().json["value"].as_bool().unwrap();
        assert!(!answer(Is::Enabled {
            target: target(off)
        }));
        assert!(answer(Is::Visible {
            target: target(off)
        }));
        assert!(!answer(Is::Visible {
            target: target("button + button")
        }));
        assert!(answer(Is::Checked {
            target: target("#tick")
        }));
        assert!(!answer(Is::Checked {
            target: target("#name")
        }));
        assert!(answer(Is::Checked {
            target: target("#styled")
        }));
        assert!(!answer(Is::Enabled {
            target: target("#styled")
        }));
    }
}
