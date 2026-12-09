//! The `Accessibility.getFullAXTree` reply, and one of its nodes as a snapshot line.

use serde::Deserialize;
use serde_json::Value;

use super::lines::{ElementState, Line};
use crate::reference::Ref;

pub(super) const TEXT_CHARS: usize = 300;
pub(super) const NAME_CHARS: usize = 150;
const VALUE_CHARS: usize = 100;
pub(super) const URL_CHARS: usize = 200;

#[derive(Deserialize)]
pub(super) struct FullTree {
    pub(super) nodes: Vec<AxNode>,
}

impl FullTree {
    /// The backend node ids of the `<iframe>`s the page shows.
    pub(super) fn iframes(&self) -> Vec<u64> {
        self.nodes
            .iter()
            .filter(|node| !node.ignored && node.role() == "Iframe")
            .filter_map(|node| node.backend_dom_node_id)
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AxNode {
    pub(super) node_id: String,
    #[serde(default)]
    pub(super) ignored: bool,
    role: Option<AxValue>,
    name: Option<AxValue>,
    description: Option<AxValue>,
    value: Option<AxValue>,
    #[serde(default)]
    properties: Vec<AxProperty>,
    #[serde(default)]
    pub(super) child_ids: Vec<String>,
    #[serde(rename = "backendDOMNodeId")]
    pub(super) backend_dom_node_id: Option<u64>,
}

#[derive(Deserialize)]
struct AxValue {
    #[serde(default)]
    value: Value,
}

#[derive(Deserialize)]
struct AxProperty {
    name: String,
    value: AxValue,
}

impl AxNode {
    pub(super) fn role(&self) -> &str {
        self.role
            .as_ref()
            .and_then(|role| role.value.as_str())
            .unwrap_or_default()
    }

    /// The text of a `StaticText` node as the page wrote it, with its spaces.
    pub(super) fn raw_text(&self) -> String {
        self.name.as_ref().map_or_default(|name| text(&name.value))
    }

    /// The `title` or `aria-describedby` text of the node itself.
    pub(super) fn description(&self) -> String {
        self.description
            .as_ref()
            .map_or_default(|description| squash(&text(&description.value)))
    }

    pub(super) fn has_value(&self) -> bool {
        self.value.is_some()
    }

    pub(super) fn name(&self) -> String {
        self.name
            .as_ref()
            .map_or_default(|name| squash(&text(&name.value)))
    }

    pub(super) fn property(&self, name: &str) -> Option<&Value> {
        self.properties
            .iter()
            .find(|property| property.name == name)
            .map(|property| &property.value.value)
    }

    pub(super) fn is(&self, name: &str) -> bool {
        self.property(name)
            .is_some_and(|value| word(value) == "true")
    }
}

pub(super) fn line(node: &AxNode, reference: Option<Ref>, depth: usize) -> Line {
    let role = match node.role() {
        "generic" if node.property("editable").is_some() => "textbox",
        role => role,
    };
    Line {
        depth,
        reference,
        role: role.to_owned(),
        name: clip(&node.name(), NAME_CHARS),
        value: node
            .value
            .as_ref()
            .map(|value| clip(&squash(&text(&value.value)), VALUE_CHARS))
            .filter(|value| !value.is_empty()),
        states: node.properties.iter().filter_map(state).collect(),
    }
}

pub(super) fn text_line(words: String, depth: usize) -> Line {
    Line {
        depth,
        reference: None,
        role: "text".to_owned(),
        name: words,
        value: None,
        states: Vec::new(),
    }
}

fn state(property: &AxProperty) -> Option<ElementState> {
    let value = &property.value.value;
    Some(match (property.name.as_str(), word(value)) {
        ("checked", "true") => ElementState::Checked,
        ("checked", "false") => ElementState::Unchecked,
        ("checked" | "pressed", "mixed") => ElementState::Mixed,
        ("pressed", "true") => ElementState::Pressed,
        ("expanded", "true") => ElementState::Expanded,
        ("expanded", "false") => ElementState::Collapsed,
        ("selected", "true") => ElementState::Selected,
        ("disabled", "true") => ElementState::Disabled,
        ("focused", "true") => ElementState::Focused,
        ("required", "true") => ElementState::Required,
        ("readonly", "true") => ElementState::Readonly,
        ("invalid", "true") => ElementState::Invalid,
        ("level", _) => ElementState::Level(u32::try_from(value.as_u64()?).ok()?),
        _ => return None,
    })
}

/// Whether `words` adds nothing to `inside`, the lowercased name of the line around it.
pub(super) fn said(words: &str, inside: &str) -> bool {
    let words = squash(words).to_lowercase();
    !words.is_empty() && inside.contains(&words)
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null | Value::Array(_) | Value::Object(_) => String::new(),
    }
}

fn word(value: &Value) -> &str {
    match value {
        Value::String(text) => text,
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        Value::Null | Value::Number(_) | Value::Array(_) | Value::Object(_) => "",
    }
}

/// Collapses whitespace runs to one space, as HTML shows text, and drops invisible
/// formatting characters such as bidi marks.
pub(super) fn squash(text: &str) -> String {
    text.split_whitespace()
        .map(|word| word.replace(invisible, ""))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn invisible(letter: char) -> bool {
    letter.is_control()
        || matches!(
            letter,
            '\u{ad}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        )
}

pub(super) fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(max_chars).collect();
    clipped.push('…');
    clipped
}
