//! What a command acts on: a ref from `stophium snapshot`, or a CSS selector as a fallback.

use std::fmt;

use serde_json::{Value, json};

use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::reference::Ref;

/// An element as the command line names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    Ref(Ref),
    Css(String),
}

impl Target {
    /// A ref when it is written like one, `@e42kqv` or `e42kqv`; a CSS selector otherwise.
    pub(crate) fn parse(text: &str) -> Result<Self> {
        if text.starts_with('@') || text.parse::<Ref>().is_ok() {
            return text.parse().map(Self::Ref);
        }
        if text.trim().is_empty() {
            return Err(Failure::new(
                Code::Usage,
                "give a ref such as @e42kqv or a CSS selector",
            ));
        }
        Ok(Self::Css(text.to_owned()))
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ref(reference) => reference.fmt(f),
            Self::Css(selector) => f.write_str(selector),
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
/// the tab, and must be from that frame's current document and still on the page. A selector
/// takes the first match in the frame, in document order.
pub(crate) fn find(frame: &mut Frame, target: &Target) -> Result<Element> {
    match target {
        Target::Ref(reference) => {
            let element = Element {
                node: reference.node,
                name: reference.to_string(),
            };
            if !frame.reach(reference.document)? {
                return Err(Failure::new(
                    Code::StaleRef,
                    format!("{reference} is from an earlier page"),
                ));
            }
            if !connected(frame, &element)? {
                return Err(gone(&element));
            }
            Ok(element)
        }
        Target::Css(selector) => select(frame, selector),
    }
}

fn select(frame: &mut Frame, selector: &str) -> Result<Element> {
    let root = frame.document()?;
    let found = frame
        .call(
            "DOM.querySelector",
            json!({"nodeId": root, "selector": selector}),
        )
        .map_err(|failure| {
            if failure.message.contains("while querying") {
                Failure::new(
                    Code::Usage,
                    format!("`{selector}` is not a valid CSS selector"),
                )
            } else {
                failure
            }
        })?;
    let node_id = found
        .get("nodeId")
        .and_then(Value::as_i64)
        .filter(|id| *id != 0)
        .ok_or_else(|| Failure::new(Code::NotFound, format!("no element matches `{selector}`")))?;
    let described = frame.call("DOM.describeNode", json!({"nodeId": node_id}))?;
    let node = described
        .pointer("/node/backendNodeId")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            Failure::new(Code::Protocol, "DOM.describeNode returned no backendNodeId")
        })?;
    Ok(Element {
        node,
        name: selector.to_owned(),
    })
}

/// Whether the element is still in its document. A removed element can live on detached,
/// and Chromium's DOM domain answers for it as for any other, so this asks the element itself
/// from an isolated world.
fn connected(frame: &mut Frame, element: &Element) -> Result<bool> {
    let connected = frame
        .call_on(
            element.node,
            "function () { return this.isConnected; }",
            &[],
        )
        .map_err(|failure| lost(element, failure))?;
    Ok(connected == Value::Bool(true))
}

/// The failure for an element that left the page.
pub(crate) fn gone(element: &Element) -> Failure {
    Failure::new(
        Code::StaleRef,
        format!("{} is no longer on the page", element.name),
    )
}

/// Turns Chromium's errors about a node into what they mean for the element: it left the
/// page, or it has no box.
pub(crate) fn lost(element: &Element, failure: Failure) -> Failure {
    let message = failure.message.as_str();
    let (code, reason) = if failure.code != Code::Protocol {
        return failure;
    } else if message.contains("No node") || message.contains("detached") {
        (Code::StaleRef, "is no longer on the page")
    } else if message.contains("box model") || message.contains("layout object") {
        (Code::Hidden, "is hidden: it has no box on the page")
    } else {
        return failure;
    };
    Failure {
        code,
        ran: failure.ran,
        message: format!("{} {reason}", element.name),
    }
}

#[cfg(test)]
mod tests {
    use super::Target;
    use crate::failure::Code;

    #[test]
    fn refs_and_selectors_are_told_apart() {
        assert!(matches!(Target::parse("@e42kqv"), Ok(Target::Ref(_))));
        assert!(matches!(Target::parse("e42kqv"), Ok(Target::Ref(_))));
        assert_eq!(
            Target::parse("#login > button").unwrap(),
            Target::Css("#login > button".to_owned())
        );
        assert_eq!(Target::parse("@e42").unwrap_err().code, Code::Usage);
        assert_eq!(Target::parse(" ").unwrap_err().code, Code::Usage);
    }
}
