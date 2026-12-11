//! What the DOM says about the nodes the accessibility tree lists: which take clicks and which
//! scroll. `DOMSnapshot.captureSnapshot` gives each node's computed cursor and overflow and
//! whether it listens for clicks, for the whole process in one call, without script. A region
//! styled to scroll is asked in the isolated world whether its content overflows it.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::json;

use crate::failure::Result;
use crate::frame::Frame;

/// Whether each region's content is taller or wider than the region.
const OVERFLOWS: &str = "function (...regions) {
  return regions.map(region => !!region && (region.scrollHeight > region.clientHeight + 1
    || region.scrollWidth > region.clientWidth + 1));
}";

/// The most regions styled to scroll that a snapshot asks whether they overflow, in page order.
const STYLED: usize = 1_000;
/// The most regions that overflow a snapshot marks as scrolling, in page order.
const REGIONS: usize = 40;

/// What one node does with the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Fact {
    pub(super) cursor: Cursor,
    /// It listens for clicks itself, as Chromium says.
    pub(super) listens: bool,
    /// Its content overflows it and it scrolls.
    pub(super) scrolls: bool,
    /// For a run of text, the element whose pointer area it is in, which an inline element
    /// the accessibility tree leaves out can be.
    pub(super) holder: Option<u64>,
}

/// Whether the cursor turns to a pointer over a node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Cursor {
    #[default]
    Plain,
    /// A pointer, as over its parent.
    Pointer,
    /// A pointer, where over its parent it is not: a pointer area starts here.
    Starts,
}

/// `nodeType` of a run of text.
const TEXT: i64 = 3;

/// The facts of every node in the frame's process, by backend node id.
pub(super) type Dom = HashMap<u64, Fact>;

#[derive(Deserialize)]
struct Captured {
    documents: Vec<Document>,
    strings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    /// The frame's id, as an index into `strings`.
    frame_id: usize,
    nodes: Nodes,
    layout: Layout,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Nodes {
    parent_index: Vec<i64>,
    node_type: Vec<i64>,
    node_name: Vec<usize>,
    backend_node_id: Vec<u64>,
    #[serde(default)]
    is_clickable: Rare,
}

#[derive(Default, Deserialize)]
struct Rare {
    index: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layout {
    node_index: Vec<usize>,
    /// Each laid-out node's cursor and overflow, as indexes into `strings`.
    styles: Vec<Vec<i64>>,
}

/// The facts of the nodes in the frame's process.
pub(super) fn read(frame: &mut Frame) -> Result<Dom> {
    let params = json!({"computedStyles": ["cursor", "overflow-y", "overflow-x"]});
    let session = Some(frame.place.session.as_str());
    let captured: Captured =
        frame
            .connection
            .call_as("DOMSnapshot.captureSnapshot", params, session)?;
    let strings = &captured.strings;
    let own = |document: &&Document| strings.get(document.frame_id) == Some(&frame.place.id);
    let mut dom = Dom::new();
    let mut styled = match captured.documents.iter().find(own) {
        Some(document) => facts(document, strings, &mut dom),
        None => Vec::new(),
    };
    styled.truncate(STYLED);
    if styled.is_empty() {
        return Ok(dom);
    }
    let read = frame.call_with(&styled, OVERFLOWS).unwrap_or_default();
    let overflows = read.as_array().map_or(&[][..], Vec::as_slice);
    let scrolling = styled.iter().zip(overflows);
    let scrolling = scrolling.filter(|(_, overflow)| **overflow == true);
    for (node, _) in scrolling.take(REGIONS) {
        dom.entry(*node).or_default().scrolls = true;
    }
    Ok(dom)
}

/// Adds the facts of the document's nodes to `dom`; returns the nodes styled to scroll, but
/// for `<html>` and `<body>`, whose scrolling is the page's.
fn facts(document: &Document, strings: &[String], dom: &mut Dom) -> Vec<u64> {
    let nodes = &document.nodes;
    let mut laid = vec![None; nodes.backend_node_id.len()];
    for (index, style) in document
        .layout
        .node_index
        .iter()
        .zip(&document.layout.styles)
    {
        let named = |at: usize| {
            let at = usize::try_from(style.get(at).copied().unwrap_or(-1)).ok()?;
            strings.get(at).map(String::as_str)
        };
        let scrolling = matches!(named(1), Some("auto" | "scroll"))
            || matches!(named(2), Some("auto" | "scroll"));
        if let Some(slot) = laid.get_mut(*index) {
            *slot = Some((named(0) == Some("pointer"), scrolling));
        }
    }
    let mut scroll = Vec::new();
    for (index, backend) in nodes.backend_node_id.iter().enumerate() {
        let Some(Some((pointer, scrolling))) = laid.get(index).copied() else {
            continue;
        };
        let parent = nodes.parent_index.get(index).copied().unwrap_or(-1);
        let parent = usize::try_from(parent)
            .ok()
            .and_then(|at| laid.get(at).copied());
        let name = nodes.node_name.get(index).and_then(|at| strings.get(*at));
        let page = name.is_some_and(|name| name == "HTML" || name == "BODY");
        let above = parent.flatten().is_some_and(|(above, _)| above);
        let cursor = match (pointer, above) {
            (false, _) => Cursor::Plain,
            (true, true) => Cursor::Pointer,
            (true, false) => Cursor::Starts,
        };
        let listens = nodes.is_clickable.index.binary_search(&index).is_ok();
        let fact = Fact {
            cursor,
            listens,
            scrolls: false,
            holder: None,
        };
        dom.insert(*backend, fact);
        scroll.extend((scrolling && !page).then_some(*backend));
    }
    let texts = nodes.node_type.iter().enumerate();
    for (index, _) in texts.filter(|(_, kind)| **kind == TEXT) {
        let holder = held(nodes, &laid, index).and_then(|at| nodes.backend_node_id.get(at));
        let text = nodes.backend_node_id.get(index);
        if let (Some(holder), Some(fact)) = (holder, text.and_then(|text| dom.get_mut(text))) {
            fact.holder = Some(*holder);
        }
    }
    scroll
}

/// The node's parent, by index.
fn parent(nodes: &Nodes, at: usize) -> Option<usize> {
    usize::try_from(*nodes.parent_index.get(at)?).ok()
}

/// The nearest element above the text where a pointer area starts, or that listens for clicks
/// under a pointer, with a pointer over every element on the way.
fn held(nodes: &Nodes, laid: &[Option<(bool, bool)>], text: usize) -> Option<usize> {
    let pointer = |at: usize| {
        laid.get(at)
            .copied()
            .flatten()
            .is_some_and(|(pointer, _)| pointer)
    };
    let mut at = parent(nodes, text)?;
    while pointer(at) {
        let up = parent(nodes, at);
        let listens = nodes.is_clickable.index.binary_search(&at).is_ok();
        if listens || !up.is_some_and(pointer) {
            return Some(at);
        }
        at = up?;
    }
    None
}
