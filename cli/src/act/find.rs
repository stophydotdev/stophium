//! Finding an element the way a person describes it, by role, text, label or placeholder, or
//! as the control that shows more of a list, in the accessibility tree. The only script is one
//! read of the page's own `rel=next` address, in the isolated world.

use std::collections::HashMap;

use serde_json::Value;

use super::perform::{Action, perform};
use super::{FindAction, done};
use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::Hand;
use crate::reference::Ref;
use crate::snapshot::{AxNode, full_tree, unmistakable};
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

impl By {
    /// How a command line writes it, as in `text=`.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Role => "role",
            Self::Text => "text",
            Self::Label => "label",
            Self::Placeholder => "placeholder",
        }
    }
}

/// The first element in page order that matches, and how many matched.
pub(super) fn find(frame: &mut Frame, wanted: &Wanted<'_>) -> Result<(AxNode, usize)> {
    let nodes = full_tree(frame)?.nodes;
    let by_id: HashMap<&str, &AxNode> = nodes.iter().map(|node| (&*node.node_id, node)).collect();
    let mut found: Vec<&AxNode> = nodes
        .iter()
        .filter(|node| !node.ignored)
        .filter_map(|node| matching(node, wanted, &by_id))
        .collect();
    found.dedup_by(|one, other| one.backend_dom_node_id == other.backend_dom_node_id);
    let Some(first) = found.first() else {
        let by = wanted.by.word();
        let named = wanted
            .name
            .map_or_default(|name| format!(" and a name with {name:?}"));
        let message = format!("no element has the {by} {:?}{named}", wanted.value);
        return Err(Failure::new(Code::NotFound, message));
    };
    Ok(((*first).clone(), found.len()))
}

/// The element an accessibility node stands for, named by a new ref, its role and its quoted
/// accessible name, such as `@42kqv button "Send"`, so a name with a line break in it keeps a
/// failure about the element on one line.
pub(super) fn element(frame: &mut Frame, node: &AxNode) -> Result<(Element, Ref)> {
    let backend = node.backend_dom_node_id;
    let reference = Ref {
        node: backend.ok_or_else(|| Failure::new(Code::Protocol, "the match has no DOM node"))?,
        document: frame.tag()?,
    };
    let (role, name) = (node.role(), node.raw_text());
    let name = name.trim();
    let element = Element {
        node: reference.node,
        name: format!("{reference} {role} {name:?}"),
    };
    Ok((element, reference))
}

/// The element `node` stands for when it matches: itself, or for a run of text, the element
/// that holds it.
fn matching<'t>(
    node: &'t AxNode,
    wanted: &Wanted<'_>,
    by_id: &HashMap<&str, &'t AxNode>,
) -> Option<&'t AxNode> {
    let has = |text: &str, part: &str| text.to_lowercase().contains(&part.to_lowercase());
    let (role, shown) = (node.role(), node.raw_text());
    let element = match wanted.by {
        By::Role => role.eq_ignore_ascii_case(wanted.value).then_some(node),
        By::Text if role == "StaticText" => {
            has(&shown, wanted.value).then(|| holder(node, by_id))?
        }
        By::Text => {
            let named_by_text = NAMED_BY_TEXT.split(' ').any(|named| named == role);
            (named_by_text && has(&shown, wanted.value)).then_some(node)
        }
        By::Label | By::Placeholder => node
            .name_sources()
            .any(|(kind, attribute, value)| {
                labels(kind, attribute) == Some(wanted.by) && has(value, wanted.value)
            })
            .then_some(node),
    }?;
    let named = wanted
        .name
        .is_none_or(|name| has(&element.raw_text(), name));
    (named && element.backend_dom_node_id.is_some()).then_some(element)
}

/// The nearest element above a run of text.
fn holder<'t>(node: &'t AxNode, by_id: &HashMap<&str, &'t AxNode>) -> Option<&'t AxNode> {
    let parent = by_id.get(node.parent_id.as_deref()?).copied()?;
    let inline = matches!(
        parent.role(),
        "StaticText" | "InlineTextBox" | "none" | "generic"
    );
    if inline && parent.parent_id.is_some() && parent.backend_dom_node_id.is_none() {
        return holder(parent, by_id);
    }
    Some(parent)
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
pub(super) fn control(frame: &mut Frame) -> Result<AxNode> {
    let nodes = full_tree(frame)?.nodes;
    let controls: Vec<&AxNode> = nodes
        .iter()
        .filter(|node| {
            !node.ignored
                && matches!(node.role(), "link" | "button")
                && node.backend_dom_node_id.is_some()
                && node.property("disabled") != Some(&Value::Bool(true))
        })
        .collect();
    let root = target::find(frame, &Target::Css("html".to_owned()))?;
    let rel = frame.call_on(root.node, REL_NEXT, &[])?;
    let found = (controls.iter())
        .find(|node| rel.is_string() && node.property("url") == Some(&rel))
        .or_else(|| controls.iter().find(|node| is_next(&node.raw_text())))
        .or_else(|| controls.iter().find(|node| labelled_next(node)));
    let none = "no control for the next page: no rel=next link, no link or button named Next, \
                Load more or Show more, and none labelled with next";
    found
        .map(|node| (*node).clone())
        .ok_or_else(|| Failure::new(Code::NotFound, none))
}

fn labelled_next(node: &AxNode) -> bool {
    node.name_sources().any(|(_, attribute, label)| {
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

/// The action `find` does, with the text it takes for fill, type and select.
pub(super) fn chosen(action: FindAction, text: Option<String>) -> Result<Action> {
    let text = || {
        text.ok_or_else(|| {
            let message = "fill, type and select take the text or option after the action";
            Failure::new(Code::Usage, message)
        })
    };
    Ok(match action {
        FindAction::Click => Action::Click,
        FindAction::Dblclick => Action::Dblclick,
        FindAction::Hover => Action::Hover,
        FindAction::Focus => Action::Focus,
        FindAction::Check => Action::Check,
        FindAction::Uncheck => Action::Uncheck,
        FindAction::Fill => Action::Fill(text()?),
        FindAction::Type => Action::Type(text()?),
        FindAction::Select => Action::Select(vec![text()?]),
    })
}

/// Acts on what `find` matched, and names it by a ref the agent can use next, as a snapshot
/// line does: `ok @42kqv button Send`, or `ok (first of 2 matches) @42kqv button Send`.
pub(super) fn act(
    frame: &mut Frame,
    hand: &mut Hand,
    wanted: &Wanted<'_>,
    action: &Action,
) -> Result<Output> {
    let (node, matches) = find(frame, wanted)?;
    let (element, reference) = element(frame, &node)?;
    let detail = perform(frame, hand, &element, action)?;
    let named = [
        ("ref", reference.to_string().into()),
        ("matches", matches.into()),
    ];
    let first = if matches > 1 {
        format!("(first of {matches} matches) ")
    } else {
        String::new()
    };
    let name = unmistakable(node.raw_text().trim());
    let shown = format!("{first}{reference} {} {name}", node.role());
    let details = detail.into_iter().chain(named);
    Ok(done(action, &element.name, Some(&shown), details))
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
