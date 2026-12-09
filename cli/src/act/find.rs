//! Finding an element the way a person describes it, by role, text, label or placeholder, or
//! as the control that shows more of a list, in the accessibility tree. The only script is one
//! read of the page's own `rel=next` address, in the isolated world.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::reference::Ref;
use crate::target::{self, Element, Target};

/// Roles whose accessible name is the text they show, so a phrase split across inline
/// elements, as in `<button>Save <b>changes</b></button>`, still finds them.
const NAMED_BY_TEXT: &str = "button checkbox heading link menuitem menuitemcheckbox menuitemradio \
    option radio switch tab treeitem";

/// The address the page itself gives for its next page, from an `<a>` or a `<link>`.
const REL_NEXT: &str = "function () {
  return this.ownerDocument.querySelector('a[rel~=next][href], link[rel~=next][href]')?.href ?? null;
}";

/// What a control that shows more calls itself, apart from an arrow before or after it.
const NAMES: &[&str] = &["next", "next page", "load more", "show more"];
const FORWARD: &[char] = &['›', '»', '→', '>'];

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

/// The first element in page order that matches, named by a ref the agent can use next, and
/// how many matched.
pub(super) fn find(frame: &mut Frame, wanted: &Wanted<'_>) -> Result<(Element, Ref, usize)> {
    let nodes = tree(frame)?;
    let by_id: HashMap<&str, &Value> = nodes
        .iter()
        .filter_map(|node| Some((node.get("nodeId")?.as_str()?, node)))
        .collect();
    let mut found: Vec<&Value> = nodes
        .iter()
        .filter(|node| node.get("ignored") != Some(&Value::Bool(true)))
        .filter_map(|node| matching(node, wanted, &by_id))
        .collect();
    found.dedup_by(|one, other| one.get("backendDOMNodeId") == other.get("backendDOMNodeId"));
    let Some(first) = found.first() else {
        let by = format!("{:?}", wanted.by).to_lowercase();
        let named = wanted
            .name
            .map_or_default(|name| format!(" and a name with {name:?}"));
        let message = format!("no element has the {by} {:?}{named}", wanted.value);
        return Err(Failure::new(Code::NotFound, message));
    };
    let (element, reference) = element(frame, first)?;
    Ok((element, reference, found.len()))
}

/// The frame's accessibility tree, its nodes in page order.
pub(super) fn tree(frame: &mut Frame) -> Result<Vec<Value>> {
    let params = json!({"frameId": frame.place.id});
    let mut tree = frame.call("Accessibility.getFullAXTree", params)?;
    let nodes = tree.get_mut("nodes").map(Value::take);
    Ok(nodes
        .and_then(|nodes| serde_json::from_value(nodes).ok())
        .unwrap_or_default())
}

/// The element an accessibility node stands for, named by a new ref, its role and its
/// accessible name, such as `@e42kqv button "Send"`.
pub(super) fn element(frame: &mut Frame, node: &Value) -> Result<(Element, Ref)> {
    let backend = node.get("backendDOMNodeId").and_then(Value::as_u64);
    let reference = Ref {
        node: backend.ok_or_else(|| Failure::new(Code::Protocol, "the match has no DOM node"))?,
        document: frame.tag()?,
    };
    let (role, name) = (text(node, "/role/value"), text(node, "/name/value").trim());
    let element = Element {
        node: reference.node,
        name: format!("{reference} {role} {name:?}"),
    };
    Ok((element, reference))
}

/// The element `node` stands for when it matches: itself, or for a run of text, the element
/// that holds it.
fn matching<'t>(
    node: &'t Value,
    wanted: &Wanted<'_>,
    by_id: &HashMap<&str, &'t Value>,
) -> Option<&'t Value> {
    let has = |text: &str, part: &str| text.to_lowercase().contains(&part.to_lowercase());
    let (role, shown) = (text(node, "/role/value"), text(node, "/name/value"));
    let element = match wanted.by {
        By::Role => role.eq_ignore_ascii_case(wanted.value).then_some(node),
        By::Text if role == "StaticText" => {
            has(shown, wanted.value).then(|| holder(node, by_id))?
        }
        By::Text => {
            let named_by_text = NAMED_BY_TEXT.split(' ').any(|named| named == role);
            (named_by_text && has(shown, wanted.value)).then_some(node)
        }
        By::Label | By::Placeholder => sources(node)
            .any(|(kind, attribute, value)| {
                labels(kind, attribute) == Some(wanted.by) && has(value, wanted.value)
            })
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
    let inline = matches!(
        text(parent, "/role/value"),
        "StaticText" | "InlineTextBox" | "none" | "generic"
    );
    if inline && parent.get("parentId").is_some() && parent.get("backendDOMNodeId").is_none() {
        return holder(parent, by_id);
    }
    Some(parent)
}

/// Each part of a node's accessible name: its source's type and attribute, and its text.
fn sources(node: &Value) -> impl Iterator<Item = (&str, &str, &str)> {
    let sources = node.pointer("/name/sources").and_then(Value::as_array);
    sources.into_iter().flatten().filter_map(|source| {
        let value = source
            .pointer("/value/value")
            .or_else(|| source.pointer("/attributeValue/value"))?;
        Some((
            text(source, "/type"),
            text(source, "/attribute"),
            value.as_str()?,
        ))
    })
}

/// What a name source with this type and attribute is: a label, from a `<label>`,
/// `aria-label` or `aria-labelledby`, or a placeholder.
fn labels(kind: &str, attribute: &str) -> Option<By> {
    match (kind, attribute) {
        ("relatedElement", _) | ("attribute", "aria-label" | "aria-labelledby") => Some(By::Label),
        ("placeholder", _) | ("attribute", "placeholder" | "aria-placeholder") => {
            Some(By::Placeholder)
        }
        _ => None,
    }
}

/// The control `next-page` clicks, the first in this order: the link to the page's `rel=next` address; a link or
/// button named like a next control; one with an `aria-label` that says next. Disabled and
/// hidden ones do not count.
pub(super) fn control(frame: &mut Frame) -> Result<Value> {
    let nodes = tree(frame)?;
    let controls: Vec<&Value> = nodes
        .iter()
        .filter(|node| {
            node.get("ignored") != Some(&Value::Bool(true))
                && matches!(text(node, "/role/value"), "link" | "button")
                && node.get("backendDOMNodeId").is_some()
                && property(node, "disabled") != Some(&Value::Bool(true))
        })
        .collect();
    let root = target::find(frame, &Target::Css("html".to_owned()))?;
    let rel = frame.call_on(root.node, REL_NEXT, &[])?;
    let found = (controls.iter())
        .find(|node| rel.is_string() && property(node, "url") == Some(&rel))
        .or_else(|| {
            controls
                .iter()
                .find(|node| is_next(text(node, "/name/value")))
        })
        .or_else(|| controls.iter().find(|node| labelled_next(node)));
    let none = "no control for the next page: no rel=next link, no link or button named Next, \
                Load more or Show more, and none labelled with next";
    found
        .map(|node| (*node).clone())
        .ok_or_else(|| Failure::new(Code::NotFound, none))
}

fn labelled_next(node: &Value) -> bool {
    sources(node).any(|(_, attribute, label)| {
        attribute == "aria-label" && label.to_lowercase().contains("next")
    })
}

/// Whether a name is `Next`, `Next page`, `Load more` or `Show more`, with or without an arrow
/// beside it, or is only an arrow.
fn is_next(name: &str) -> bool {
    let words = name
        .trim_matches(|character: char| character.is_whitespace() || FORWARD.contains(&character))
        .to_lowercase();
    NAMES.contains(&words.as_str()) || (words.is_empty() && !name.trim().is_empty())
}

fn property<'v>(node: &'v Value, name: &str) -> Option<&'v Value> {
    let properties = node.get("properties")?.as_array()?;
    let property = properties
        .iter()
        .find(|property| text(property, "/name") == name)?;
    property.pointer("/value/value")
}

pub(super) fn text<'v>(value: &'v Value, pointer: &str) -> &'v str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::is_next;

    #[test]
    fn names_that_say_next_match_with_or_without_an_arrow() {
        for name in [
            "Next",
            "Next ›",
            "next page »",
            "›",
            "→",
            "Load more",
            "Show more",
        ] {
            assert!(is_next(name), "{name}");
        }
        for name in ["", "Previous", "‹ Prev", "Next steps", "Nextdoor"] {
            assert!(!is_next(name), "{name}");
        }
    }
}
