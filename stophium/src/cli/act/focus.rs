use serde_json::{Value, json};

use super::ready::{Use, attempt};
use crate::cdp::frame::Frame;
use crate::cdp::input::Hand;
use crate::cdp::target::{Element, lost};
use crate::cdp::text;
use crate::failure::{Code, Failure, Result};

/// A walk from the document cannot pass a closed shadow root above the element. A closed root
/// reports its host as focused and hides its focused element, which only DevTools sees. Which
/// elements can host a shadow root is fixed by the DOM standard. `DOM.readNode`'s `focused`
/// walks from the document and has no caret rule, so it says no for a field in a closed root and
/// yes where the focus moved on inside an editable region.
const FOCUSED: &str = "function (end) {
  const root = this.getRootNode();
  let active = root.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  const caret = root.getSelection?.()?.anchorNode;
  const inside = this.isContentEditable && this.contains(active) && active.contains(caret);
  const focused = active === this || inside;
  if (end) return focused ? active : null;
  const hosts = /^(article|aside|blockquote|body|div|footer|h[1-6]|header|main|nav|p|section|span)$|-/;
  const shown = ['id', 'class'].filter(name => active?.hasAttribute(name))
    .map(name => ` ${name}=${JSON.stringify(active.getAttribute(name))}`).join('');
  const taker = active && active !== document.body && `<${active.localName}${shown}>`;
  const mayHost = focused && !active.shadowRoot && hosts.test(active.localName);
  return [focused, navigator.platform.startsWith('Mac'), mayHost, taker];
}";

const ROOT_FOCUSED: &str = "function () { return this.activeElement !== null; }";

type Focus = std::result::Result<bool, Option<String>>;

/// Chromium answers a move only at the next frame, and dispatches a queued move as soon as a
/// press follows it, so the page still sees the move first.
pub(super) fn click_into(frame: &mut Frame, hand: &mut Hand, element: &Element) -> Result<bool> {
    if let Ok(mac) = focused(frame, element)? {
        return Ok(mac);
    }
    if let Some(aim) = attempt(frame, hand, element, Use::Press)?.ok().flatten() {
        let to = frame.in_tab(aim.at)?;
        hand.move_sending(frame, to)?;
        hand.clicks(frame, 1)?;
    } else {
        focus(frame, element)?;
    }
    keeps_focus(frame, element)
}

pub(super) fn keeps_focus(frame: &mut Frame, element: &Element) -> Result<bool> {
    focused(frame, element)?.map_err(|taker| {
        let name = &element.name;
        let message = taker.map_or_else(
            || format!("{name} lost the focus to another element as it took it"),
            |taker| format!("{name} lost the focus to {taker} as it took it; target that instead"),
        );
        Failure::new(Code::Covered, message)
    })
}

fn focused(frame: &mut Frame, element: &Element) -> Result<Focus> {
    let seen = frame.call_on(element.node, FOCUSED, &[]);
    let seen = seen.map_err(|failure| lost(element, failure))?;
    let yes = |index: usize| seen.get(index) == Some(&Value::Bool(true));
    if !yes(0) {
        return Ok(Err(seen.get(3).and_then(Value::as_str).map(shown)));
    }
    if yes(2) && in_closed_root(frame, element).map_err(|failure| lost(element, failure))? {
        return Ok(Err(None));
    }
    Ok(Ok(yes(1)))
}

fn in_closed_root(frame: &mut Frame, element: &Element) -> Result<bool> {
    let walk = json!({"objectId": frame.object(element.node)?, "functionDeclaration": FOCUSED,
        "arguments": [{"value": true}]});
    let end = frame.call("Runtime.callFunctionOn", walk)?;
    let Some(end) = text(&end, "/result/objectId") else {
        return Ok(true);
    };
    let described = frame.call("DOM.describeNode", json!({"objectId": end, "depth": 0}))?;
    let roots = described
        .pointer("/node/shadowRoots")
        .and_then(Value::as_array);
    let closed = roots
        .into_iter()
        .flatten()
        .filter(|root| root["shadowRootType"] == "closed");
    for root in closed.filter_map(|root| root["backendNodeId"].as_u64()) {
        if frame.call_on(root, ROOT_FOCUSED, &[])? == Value::Bool(true) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The page's tag text with line breaks, bidirectional controls and other control characters
/// escaped, so a page cannot split or reorder the message it goes into.
fn shown(tag: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{2028}' | '\u{2029}' | '\u{200e}' | '\u{200f}' | '\u{061c}'
            )
            || ('\u{202a}'..='\u{202e}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c)
    };
    tag.chars()
        .map(|c| {
            if hidden(c) {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

pub(super) fn focus(frame: &mut Frame, element: &Element) -> Result<()> {
    frame
        .call("DOM.focus", json!({"backendNodeId": element.node}))
        .map_err(|failure| lost(element, failure))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{FOCUSED, focus, shown};
    use crate::cdp::frame::Frame;
    use crate::cdp::target::{Target, find};
    use crate::cli::testing::Session;

    #[test]
    fn the_walk_to_the_focus_ends_nowhere_once_the_element_lost_it() {
        let session = Session::open("<div id=editor contenteditable>Draft</div><input id=field>");
        let mut frame = session.scope().frame;
        let editor = find(&mut frame, &Target::Css("#editor".to_owned())).unwrap();
        let field = find(&mut frame, &Target::Css("#field".to_owned())).unwrap();
        let end = [json!({"value": true})];
        let walk = |page: &mut Frame| page.call_on(editor.node, FOCUSED, &end).unwrap();
        focus(&mut frame, &editor).unwrap();
        assert_ne!(walk(&mut frame), Value::Null, "the editor has the focus");
        focus(&mut frame, &field).unwrap();
        assert_eq!(walk(&mut frame), Value::Null, "the field took it");
    }

    #[test]
    fn a_tag_cannot_split_or_reorder_the_message() {
        assert_eq!(
            shown("<b id=\"a\u{2028}b\u{202e}c\n\">"),
            "<b id=\"a\\u{2028}b\\u{202e}c\\u{a}\">"
        );
        assert_eq!(shown("<input id=\"name\">"), "<input id=\"name\">");
    }
}
