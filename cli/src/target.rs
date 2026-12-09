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
/// the tab, and must be from that frame's current document and still on the page: a removed
/// element can live on detached, and the DOM domain answers for it as for any other, so the
/// element itself says whether it is connected, from an isolated world. A selector takes the
/// first match in the frame, in document order.
pub(crate) fn find(frame: &mut Frame, target: &Target) -> Result<Element> {
    let selector = match target {
        Target::Css(selector) => selector,
        Target::Ref(reference) => {
            let element = Element {
                node: reference.node,
                name: reference.to_string(),
            };
            if !frame.reach(reference.document)? {
                let stale = format!("{reference} is from an earlier page");
                return Err(Failure::new(Code::StaleRef, stale));
            }
            let connected = frame.call_on(
                element.node,
                "function () { return this.isConnected; }",
                &[],
            );
            if connected.map_err(|failure| lost(&element, failure))? != true {
                let gone = format!("{reference} is no longer on the page");
                return Err(Failure::new(Code::StaleRef, gone));
            }
            return Ok(element);
        }
    };
    let root = frame.document()?;
    let found = frame.call(
        "DOM.querySelector",
        json!({"nodeId": root, "selector": selector}),
    );
    let found = found.map_err(|failure| invalid(selector, failure))?;
    let node_id = found
        .get("nodeId")
        .and_then(Value::as_i64)
        .filter(|id| *id != 0);
    let node_id = node_id
        .ok_or_else(|| Failure::new(Code::NotFound, format!("no element matches `{selector}`")))?;
    let described = frame.call("DOM.describeNode", json!({"nodeId": node_id}))?;
    let node = described
        .pointer("/node/backendNodeId")
        .and_then(Value::as_u64);
    let node = node.ok_or_else(|| {
        Failure::new(Code::Protocol, "DOM.describeNode returned no backendNodeId")
    })?;
    Ok(Element {
        node,
        name: selector.clone(),
    })
}

/// A failed `DOM.querySelector` or `DOM.querySelectorAll`: a usage failure when `selector` is
/// not valid CSS.
pub(crate) fn invalid(selector: &str, failure: Failure) -> Failure {
    if failure.message.contains("while querying") {
        let message = format!("`{selector}` is not a valid CSS selector");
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
    use crate::failure::Code;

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
