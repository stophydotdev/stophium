//! Finding an element the way a person describes it, by role, text, label or placeholder, in
//! the accessibility tree rather than with page script.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::target::Element;

/// Roles whose accessible name is the text they show, so a phrase split across inline
/// elements, as in `<button>Save <b>changes</b></button>`, still finds them.
const NAMED_BY_TEXT: &[&str] = &[
    "button",
    "checkbox",
    "heading",
    "link",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "switch",
    "tab",
    "treeitem",
];

/// How `find` describes the element it looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum By {
    /// An ARIA role such as `button`, `link` or `textbox`.
    Role,
    /// Text the element shows.
    Text,
    /// The text of its `<label>`, `aria-label` or `aria-labelledby`.
    Label,
    /// The placeholder of a field.
    Placeholder,
}

/// What to look for. Matches ignore case and match part of the text.
pub(crate) struct Wanted<'w> {
    pub(crate) by: By,
    pub(crate) value: &'w str,
    /// The accessible name must also contain this.
    pub(crate) name: Option<&'w str>,
}

/// The first element in page order that matches, and how many matched.
pub(crate) fn find(frame: &mut Frame, wanted: &Wanted<'_>) -> Result<(Element, usize)> {
    let tree = frame.call(
        "Accessibility.getFullAXTree",
        json!({"frameId": frame.place.id}),
    )?;
    let nodes: Vec<&Value> = tree
        .get("nodes")
        .and_then(Value::as_array)
        .map_or_default(|nodes| nodes.iter().collect());
    let by_id: HashMap<&str, &Value> = nodes
        .iter()
        .filter_map(|node| Some((node.get("nodeId")?.as_str()?, *node)))
        .collect();
    let mut found: Vec<&Value> = Vec::new();
    for node in nodes
        .iter()
        .filter(|node| node.get("ignored") != Some(&Value::Bool(true)))
    {
        let Some(element) = matching(node, wanted, &by_id) else {
            continue;
        };
        let backend = |candidate: &Value| candidate.get("backendDOMNodeId").cloned();
        if found
            .last()
            .is_none_or(|last| backend(last) != backend(element))
        {
            found.push(element);
        }
    }
    let first = found.first().ok_or_else(|| {
        let named = wanted
            .name
            .map_or_else(String::new, |name| format!(" and a name with {name:?}"));
        Failure::new(
            Code::NotFound,
            format!(
                "no element has {} {:?}{named}",
                noun(wanted.by),
                wanted.value
            ),
        )
    })?;
    let element = Element {
        node: first
            .get("backendDOMNodeId")
            .and_then(Value::as_u64)
            .ok_or_else(|| Failure::new(Code::Protocol, "the match has no DOM node"))?,
        name: format!(
            "{} {:?}",
            text(first, "/role/value"),
            text(first, "/name/value").trim()
        ),
    };
    Ok((element, found.len()))
}

/// The element `node` stands for when it matches: itself, or for a run of text, the element
/// that holds it.
fn matching<'t>(
    node: &'t Value,
    wanted: &Wanted<'_>,
    by_id: &HashMap<&str, &'t Value>,
) -> Option<&'t Value> {
    let has =
        |haystack: &str, needle: &str| haystack.to_lowercase().contains(&needle.to_lowercase());
    let role = text(node, "/role/value");
    let element = match wanted.by {
        By::Role => role.eq_ignore_ascii_case(wanted.value).then_some(node),
        By::Text if role == "StaticText" => {
            has(text(node, "/name/value"), wanted.value).then(|| holder(node, by_id))?
        }
        By::Text => (NAMED_BY_TEXT.contains(&role) && has(text(node, "/name/value"), wanted.value))
            .then_some(node),
        By::Label | By::Placeholder => sources(node)
            .any(|(kind, value)| kind == source(wanted.by) && has(value, wanted.value))
            .then_some(node),
    }?;
    let named = wanted
        .name
        .is_none_or(|name| has(text(element, "/name/value"), name));
    (named && element.get("backendDOMNodeId").is_some()).then_some(element)
}

/// The nearest element above a run of text.
fn holder<'t>(node: &'t Value, by_id: &HashMap<&str, &'t Value>) -> Option<&'t Value> {
    let parent = by_id.get(node.get("parentId")?.as_str()?).copied()?;
    if matches!(
        text(parent, "/role/value"),
        "StaticText" | "InlineTextBox" | "none" | "generic"
    ) && parent.get("parentId").is_some()
        && parent.get("backendDOMNodeId").is_none()
    {
        return holder(parent, by_id);
    }
    Some(parent)
}

/// Where each part of a node's accessible name came from: `label` for a `<label>`,
/// `aria-label` or `aria-labelledby`, `placeholder` for a placeholder.
fn sources(node: &Value) -> impl Iterator<Item = (&'static str, &str)> {
    node.pointer("/name/sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|source| {
            let value = source
                .pointer("/value/value")
                .or_else(|| source.pointer("/attributeValue/value"))?
                .as_str()?;
            let kind = match (text(source, "/type"), text(source, "/attribute")) {
                ("relatedElement", _) | ("attribute", "aria-label" | "aria-labelledby") => "label",
                ("placeholder", _) | ("attribute", "placeholder" | "aria-placeholder") => {
                    "placeholder"
                }
                _ => return None,
            };
            Some((kind, value))
        })
}

fn source(by: By) -> &'static str {
    match by {
        By::Placeholder => "placeholder",
        By::Role | By::Text | By::Label => "label",
    }
}

fn noun(by: By) -> &'static str {
    match by {
        By::Role => "the role",
        By::Text => "the text",
        By::Label => "the label",
        By::Placeholder => "the placeholder",
    }
}

fn text<'v>(value: &'v Value, pointer: &str) -> &'v str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}
