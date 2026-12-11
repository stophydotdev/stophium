//! What a command acts on: a ref from `stophium snapshot`; an element found by its text or its
//! role and name, as `find` finds one; or a CSS selector as a fallback.

use std::fmt;

use serde_json::json;

use crate::act::{By, locate};
use crate::cdp::unknown;
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::reference::Ref;

/// An element as the command line names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    Ref(Ref),
    Css(String),
    /// `text=Save`, or `role=button[name="Save"]`: the first element in page order that shows
    /// the text, or has the role and a name with these words, ignoring case.
    Found {
        by: By,
        value: String,
        name: Option<String>,
    },
}

impl Target {
    /// A ref when it is written like one, `@42kqv` or `42kqv`; `text=` and `role=` as
    /// [`Target::Found`]; a CSS selector otherwise.
    pub(crate) fn parse(text: &str) -> Result<Self> {
        if text.starts_with('@') || text.parse::<Ref>().is_ok() {
            return text.parse().map(Self::Ref);
        }
        if let Some(shown) = text.strip_prefix("text=") {
            let (by, value, name) = (By::Text, unquoted(shown), None);
            return Ok(Self::Found { by, value, name });
        }
        if let Some(role) = text.strip_prefix("role=") {
            let (role, name) = role.split_once('[').unwrap_or((role, ""));
            let name = name
                .strip_suffix(']')
                .and_then(|name| name.strip_prefix("name="));
            let (by, value, name) = (By::Role, role.trim().to_owned(), name.map(unquoted));
            return Ok(Self::Found { by, value, name });
        }
        if text.trim().is_empty() {
            return Err(Failure::new(
                Code::Usage,
                "give a ref such as @42kqv or a CSS selector",
            ));
        }
        Ok(Self::Css(text.to_owned()))
    }
}

/// The text with the quotes around it, if any, taken off.
fn unquoted(text: &str) -> String {
    let text = text.trim();
    let quoted = ['"', '\'']
        .into_iter()
        .find_map(|quote| text.strip_prefix(quote)?.strip_suffix(quote));
    quoted.unwrap_or(text).to_owned()
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ref(reference) => reference.fmt(f),
            Self::Css(selector) => f.write_str(selector),
            Self::Found {
                by: By::Role,
                value,
                name: Some(name),
            } => write!(f, "role={value}[name={name:?}]"),
            Self::Found { by, value, .. } => write!(f, "{}={value}", by.word()),
        }
    }
}

/// One element on the page, by Chromium's backend node id, and the name the command gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Element {
    pub(crate) node: u64,
    pub(crate) name: String,
}

/// The element `target` names. A ref moves the frame to the frame it belongs to, anywhere in
/// the tab, and must be from that frame's current document and still on the page: a removed
/// element can live on detached, and the DOM domain answers for it as for any other, so the
/// browser reads whether it is connected, or else the element says so from an isolated world.
/// A selector takes the first match in the frame, in document order.
pub(crate) fn find(frame: &mut Frame, target: &Target) -> Result<Element> {
    find_reading(frame, target, false)
}

/// [`find`] for an action that reads the element's state and box next: a ref's check goes
/// with that read, in one round trip, and [`element::placed`] takes its answers.
pub(crate) fn find_placing(frame: &mut Frame, target: &Target) -> Result<Element> {
    find_reading(frame, target, true)
}

fn find_reading(frame: &mut Frame, target: &Target, placing: bool) -> Result<Element> {
    let selector = match target {
        Target::Css(selector) => selector,
        Target::Found { by, value, name } => return locate(frame, *by, value, name.as_deref()),
        Target::Ref(reference) => {
            let element = Element {
                node: reference.node,
                name: reference.to_string(),
            };
            if !frame.reach(reference.document)? {
                let stale = format!("{reference} is from an earlier page");
                return Err(Failure::new(Code::StaleRef, stale));
            }
            let read = json!({"backendNodeId": element.node, "what": "connected"});
            let read = ("DOM.readNode", read);
            let connected = if placing {
                let metrics = ("Page.getLayoutMetrics", json!({}));
                let [connected, tree, model, metrics] = frame.together([
                    read,
                    element::tree_call(&element),
                    element::box_call(&element),
                    metrics,
                ])?;
                frame.primed = Some((element.node, [tree, model, metrics]));
                connected
            } else {
                frame.call(read.0, read.1)
            };
            let connected = match connected {
                Err(failure) if unknown(&failure) => frame.call_on(
                    element.node,
                    "function () { return this.isConnected; }",
                    &[],
                ),
                answer => answer.map(|reply| reply.get("value").cloned().unwrap_or_default()),
            };
            if connected.map_err(|failure| lost(&element, failure))? != true {
                let gone = format!("{reference} is no longer on the page");
                return Err(Failure::new(Code::StaleRef, gone));
            }
            return Ok(element);
        }
    };
    let node = frame.query(selector)?.ok_or_else(|| unmatched(selector))?;
    Ok(Element {
        node,
        name: selector.clone(),
    })
}

/// What else names an element, for a selector that is not valid CSS.
pub(crate) const OTHERS: &str =
    ": name it by a ref, `text=<words it shows>` or `role=<role>[name=<its name>]`";

/// The failure for a selector that matches no element.
pub(crate) fn unmatched(selector: &str) -> Failure {
    Failure::new(Code::NotFound, format!("no element matches `{selector}`"))
}

/// A failed `DOM.querySelector` or `DOM.querySelectorAll`: a usage failure when `selector` is
/// not valid CSS.
pub(crate) fn invalid(selector: &str, failure: Failure) -> Failure {
    if failure.message.contains("while querying") {
        let message = format!("`{selector}` is not a valid CSS selector{OTHERS}");
        Failure::new(Code::Usage, message)
    } else {
        failure
    }
}

/// Turns Chromium's errors about a node into what they mean for the element: it left the
/// page, or it has no box.
pub(crate) fn lost(element: &Element, failure: Failure) -> Failure {
    let says = |words: [&str; 2]| {
        failure.code == Code::Protocol && words.iter().any(|word| failure.message.contains(word))
    };
    let (code, reason) = if says(["No node", "detached"]) {
        (Code::StaleRef, "is no longer on the page")
    } else if says(["box model", "layout object"]) {
        (Code::Hidden, "is hidden: it has no box on the page")
    } else {
        return failure;
    };
    Failure {
        code,
        message: format!("{} {reason}", element.name),
        ..failure
    }
}

#[cfg(test)]
mod tests {
    use super::Target;
    use crate::act::By;
    use crate::failure::Code;

    #[test]
    fn text_and_role_targets_are_read_with_or_without_quotes() {
        let found = |by, value: &str, name: Option<&str>| Target::Found {
            by,
            value: value.to_owned(),
            name: name.map(str::to_owned),
        };
        let cases = [
            ("text=Select a plan", found(By::Text, "Select a plan", None)),
            ("text=\"Account\"", found(By::Text, "Account", None)),
            (
                "role=button[name=\"Save\"]",
                found(By::Role, "button", Some("Save")),
            ),
            (
                "role=link[name='Next ›']",
                found(By::Role, "link", Some("Next ›")),
            ),
            ("role=checkbox", found(By::Role, "checkbox", None)),
        ];
        for (text, wanted) in cases {
            assert_eq!(Target::parse(text).unwrap(), wanted, "{text}");
        }
    }

    #[test]
    fn refs_and_selectors_are_told_apart() {
        assert!(matches!(Target::parse("@e42kqv"), Ok(Target::Ref(_))));
        assert!(matches!(Target::parse("e42kqv"), Ok(Target::Ref(_))));
        assert_eq!(
            Target::parse("#login > button").unwrap(),
            Target::Css("#login > button".to_owned())
        );
        assert!(
            ["@e42", " "]
                .iter()
                .all(|bad| Target::parse(bad).is_err_and(|failure| failure.code == Code::Usage))
        );
    }
}
