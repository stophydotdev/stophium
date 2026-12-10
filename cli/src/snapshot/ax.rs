//! The `Accessibility.getFullAXTree` reply, and one of its nodes as a snapshot line.

use serde::Deserialize;
use serde_json::Value;

use super::Line;
use crate::reference::Ref;

pub(super) const TEXT_CHARS: usize = 300;
pub(super) const NAME_CHARS: usize = 150;
const VALUE_CHARS: usize = 100;
pub(super) const URL_CHARS: usize = 200;

/// Properties shown as a state of their own name when they are `true`.
const FLAGS: [&str; 9] = [
    "checked", "pressed", "expanded", "selected", "disabled", "focused", "required", "readonly",
    "invalid",
];

#[derive(Deserialize)]
pub(crate) struct FullTree {
    pub(crate) nodes: Vec<AxNode>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AxNode {
    pub(crate) node_id: String,
    pub(crate) parent_id: Option<String>,
    #[serde(default)]
    pub(crate) ignored: bool,
    role: Option<AxValue>,
    name: Option<AxValue>,
    description: Option<AxValue>,
    value: Option<AxValue>,
    #[serde(default)]
    properties: Vec<AxProperty>,
    #[serde(default)]
    pub(super) child_ids: Vec<String>,
    #[serde(rename = "backendDOMNodeId")]
    pub(crate) backend_dom_node_id: Option<u64>,
}

#[derive(Clone, Deserialize)]
struct AxValue {
    #[serde(default)]
    value: Value,
    /// Where each part of a name comes from.
    #[serde(default)]
    sources: Vec<AxSource>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxSource {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    attribute: String,
    value: Option<AxValue>,
    attribute_value: Option<AxValue>,
}

#[derive(Clone, Deserialize)]
struct AxProperty {
    name: String,
    value: AxValue,
}

impl AxNode {
    pub(crate) fn role(&self) -> &str {
        let role = self.role.as_ref().and_then(|role| role.value.as_str());
        role.unwrap_or_default()
    }

    /// The text of a `StaticText` node as the page wrote it, with its spaces.
    pub(crate) fn raw_text(&self) -> String {
        self.name.as_ref().map_or_default(|name| text(&name.value))
    }

    pub(super) fn name(&self) -> String {
        squash(&self.raw_text())
    }

    /// The `title` or `aria-describedby` text of the node itself.
    pub(super) fn description(&self) -> String {
        let description = self.description.as_ref();
        description.map_or_default(|description| squash(&text(&description.value)))
    }

    pub(super) fn has_value(&self) -> bool {
        self.value.is_some()
    }

    pub(crate) fn property(&self, name: &str) -> Option<&Value> {
        let found = self
            .properties
            .iter()
            .find(|property| property.name == name);
        found.map(|property| &property.value.value)
    }

    /// Each part of the node's accessible name: its source's type and attribute, and its text.
    pub(crate) fn name_sources(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let sources = self.name.iter().flat_map(|name| &name.sources);
        sources.filter_map(|source| {
            let values = [&source.value, &source.attribute_value]
                .into_iter()
                .flatten();
            let value = values
                .map(|value| &value.value)
                .find(|value| !value.is_null())?;
            Some((
                source.kind.as_str(),
                source.attribute.as_str(),
                value.as_str()?,
            ))
        })
    }

    pub(super) fn focusable(&self) -> bool {
        self.property("focusable")
            .is_some_and(|value| text(value) == "true")
    }

    /// The node's line, with a ref when an agent can act on it.
    pub(super) fn line(&self, reference: Option<Ref>, depth: usize) -> Line {
        let role = match self.role() {
            "generic" if self.property("editable").is_some() => "textbox",
            role => role,
        };
        let value = self.value.as_ref();
        let value = value.map(|value| clip(&squash(&text(&value.value)), VALUE_CHARS));
        let value = value.filter(|value| !value.is_empty());
        let name = self.name();
        let placeholder = self
            .name_sources()
            .find(|(kind, ..)| *kind == "placeholder");
        let placeholder = placeholder.map(|(.., shown)| clip(&squash(shown), NAME_CHARS));
        let hides = |shown: &String| !shown.is_empty() && !said(shown, &name.to_lowercase());
        Line {
            depth,
            reference,
            role: role.to_owned(),
            name: clip(&name, NAME_CHARS),
            placeholder: placeholder.filter(hides).filter(|_| value.is_none()),
            value,
            states: self.properties.iter().filter_map(state).collect(),
            row: None,
        }
    }
}

/// A `text` line of `words`.
pub(super) fn text_line(words: String, depth: usize) -> Line {
    Line {
        depth,
        reference: None,
        role: "text".to_owned(),
        name: words,
        value: None,
        states: Vec::new(),
        row: None,
        placeholder: None,
    }
}

fn state(property: &AxProperty) -> Option<String> {
    let value = &property.value.value;
    let name = property.name.as_str();
    Some(match (name, text(value).as_str()) {
        ("level", _) => format!("level={}", u32::try_from(value.as_u64()?).ok()?),
        ("checked", "false") => "unchecked".to_owned(),
        ("expanded", "false") => "collapsed".to_owned(),
        ("checked" | "pressed", "mixed") => "mixed".to_owned(),
        (_, "true") if FLAGS.contains(&name) => name.to_owned(),
        _ => return None,
    })
}

/// Whether `words` adds nothing to `inside`, the lowercased name of the line around it.
pub(super) fn said(words: &str, inside: &str) -> bool {
    let words = squash(words).to_lowercase();
    !words.is_empty() && inside.contains(&words)
}

/// A string, number or boolean as text; anything else as nothing.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(_) | Value::Bool(_) => value.to_string(),
        Value::Null | Value::Array(_) | Value::Object(_) => String::new(),
    }
}

/// Collapses whitespace runs to one space, as HTML shows text, and drops invisible
/// formatting characters such as bidi marks.
pub(super) fn squash(text: &str) -> String {
    let invisible = |letter: char| {
        letter.is_control()
            || matches!(letter, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    };
    let words = text
        .split_whitespace()
        .map(|word| word.replace(invisible, ""));
    let words: Vec<String> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

pub(super) fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    text.chars().take(max_chars).chain(['…']).collect()
}
