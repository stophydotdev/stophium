//! Whether typing into a field can draw an answer a moment later, as a debounced autocomplete
//! does: only then does settling give the page time to start answering.

use serde_json::{Value, json};

use crate::cdp::{field, text};
use crate::failure::Result;
use crate::frame::Frame;
use crate::target::Element;

/// The events a handler reads typed text with, once the field holds it: one listening for
/// either on the field may answer after a delay. Key presses and `beforeinput` come before the
/// text is in the field.
const TYPING: [&str; 2] = ["input", "keyup"];
/// The object group the field's object in the main world joins, released once read.
const GROUP: &str = "stophium-typing";

/// Whether typing into the element, or the focused one for `None`, can draw a late answer: it
/// offers suggestions, as a combobox or a field with `aria-autocomplete` does, or a handler of
/// the page listens on it for keys or input. `DOMDebugger.getEventListeners` lists only the
/// handlers of the world the object it reads belongs to, so the field is resolved in the page's
/// main world, where nothing runs: no script is called there.
pub(super) fn answers(frame: &mut Frame, element: Option<&Element>) -> Result<bool> {
    let node = match element {
        Some(element) => element.node,
        None => match frame.query(":focus")? {
            Some(node) => node,
            None => return Ok(false),
        },
    };
    let [described, resolved] = frame.together([
        (
            "DOM.describeNode",
            json!({"backendNodeId": node, "depth": 0}),
        ),
        (
            "DOM.resolveNode",
            json!({"backendNodeId": node, "objectGroup": GROUP}),
        ),
    ])?;
    let suggests = described.is_ok_and(|described| {
        let attributes = described.pointer("/node/attributes");
        attributes.is_some_and(offers)
    });
    let listening = match resolved {
        Ok(resolved) if !suggests => {
            let object = field(&resolved, "/object/objectId", "DOM.resolveNode")?;
            let read = json!({"objectId": object, "depth": 1});
            let listeners = frame.call("DOMDebugger.getEventListeners", read)?;
            let listeners = listeners.get("listeners").and_then(Value::as_array);
            let kinds = listeners.into_iter().flatten();
            kinds
                .filter_map(|listener| text(listener, "/type"))
                .any(|kind| TYPING.contains(&kind))
        }
        _ => false,
    };
    frame.send("Runtime.releaseObjectGroup", json!({"objectGroup": GROUP}))?;
    Ok(suggests || listening)
}

/// Whether a field's attributes, as `DOM.describeNode` lists them, name and value in turn, say
/// it shows suggestions or a popup as it is typed into.
fn offers(attributes: &Value) -> bool {
    let attributes = attributes.as_array().map_or_default(Vec::as_slice);
    attributes.chunks(2).any(|pair| match pair {
        [name, value] => matches!(
            (name.as_str(), value.as_str()),
            (Some("role"), Some("combobox"))
                | (Some("aria-autocomplete"), Some("list" | "both" | "inline"))
                | (
                    Some("aria-haspopup"),
                    Some("true" | "listbox" | "menu" | "grid" | "tree")
                )
                | (Some("aria-controls" | "aria-owns"), Some(_))
        ),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::answers;
    use crate::target::{Target, find};
    use crate::testing::Session;

    #[test]
    fn only_a_field_that_listens_for_text_or_offers_suggestions_gets_time_to_answer() {
        let session = Session::open(
            "<input id=plain><input id=listening oninput=1><input id=keys onkeydown=1>
             <input id=combobox role=combobox><input id=listed aria-autocomplete=list>",
        );
        let mut frame = session.scope().frame;
        let mut answered = |selector: &str| {
            let field = find(&mut frame, &Target::Css(selector.to_owned())).unwrap();
            answers(&mut frame, Some(&field)).unwrap()
        };
        assert!(!answered("#plain"));
        assert!(answered("#listening"), "a handler reads what was typed");
        assert!(!answered("#keys"), "key handlers run before the text is in");
        assert!(answered("#combobox"));
        assert!(answered("#listed"));
    }
}
