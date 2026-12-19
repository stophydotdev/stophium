//! The part of a page a snapshot reads: elements with refs, the main content, what is in the
//! viewport, or one element's subtree, each alone or together.

use std::collections::HashMap;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Line;
use super::ax::{AxNode, FullTree};
use crate::cdp::frame::Frame;
use crate::failure::Result;

#[cfg(test)]
mod tests;

/// What a snapshot reads and how much of it prints. The snapshots after the agent's actions
/// keep to the mode of its last one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Mode {
    pub(crate) max_chars: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) scope: Vec<Region>,
    /// Only the element this ref or CSS selector names, and what is inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) within: Option<String>,
}

impl Mode {
    /// The whole page, up to `max_chars`, or only its elements with refs when `interactive`.
    pub(crate) fn whole(interactive: bool, max_chars: usize) -> Self {
        let scope = if interactive {
            vec![Region::Interactive]
        } else {
            Vec::new()
        };
        Self {
            max_chars,
            scope,
            within: None,
        }
    }

    pub(crate) fn has(&self, region: Region) -> bool {
        self.scope.contains(&region)
    }
}

/// A part of the page a snapshot can keep to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Region {
    /// Only elements with a ref, one per line without nesting.
    Interactive,
    /// Only the page's main content: its `main` landmark, or else its largest article.
    Main,
    /// Only what shows in the viewport, and the sections around it.
    Viewport,
}

/// The backend node id of the page's main content: its first `main` landmark, or else the
/// article with the most text in it. `None` when it has neither, and all of it is read.
pub(super) fn main(tree: &FullTree) -> Option<u64> {
    let by_id: HashMap<&str, &AxNode> = tree
        .nodes
        .iter()
        .map(|node| (node.node_id.as_str(), node))
        .collect();
    let shown = |role: &'static str| {
        let nodes = tree.nodes.iter();
        nodes.filter(move |node| !node.ignored && node.role() == role)
    };
    let landmark = shown("main").next();
    let article = || shown("article").max_by_key(|node| text_chars(&by_id, node));
    landmark.or_else(article)?.backend_dom_node_id
}

/// How many characters of text are inside `node`.
fn text_chars(by_id: &HashMap<&str, &AxNode>, node: &AxNode) -> usize {
    let own = match node.role() {
        "StaticText" => node.raw_text().chars().count(),
        _ => 0,
    };
    let children = node
        .child_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()));
    own + children
        .map(|child| text_chars(by_id, child))
        .sum::<usize>()
}

/// Whether each element and text of the frame's document shows in the viewport, by backend
/// node id, read from its layout without running script.
pub(super) fn visible(frame: &mut Frame) -> Result<HashMap<u64, bool>> {
    let metrics = frame.call("Page.getLayoutMetrics", json!({}))?;
    let number = |path: &str| metrics.pointer(path).and_then(Value::as_f64);
    let view = ["pageX", "pageY", "clientWidth", "clientHeight"]
        .map(|field| number(&format!("/cssLayoutViewport/{field}")).unwrap_or_default());
    let [left, top, width, height] = view;
    let captured = frame.call("DOMSnapshot.captureSnapshot", json!({"computedStyles": []}))?;
    let document = captured.pointer("/documents/0").unwrap_or(&Value::Null);
    let numbers = |path: &str| {
        let found = document.pointer(path).and_then(Value::as_array);
        found.map_or_default(|found| found.iter().filter_map(Value::as_u64).collect::<Vec<_>>())
    };
    let backend = numbers("/nodes/backendNodeId");
    let indexes = numbers("/layout/nodeIndex");
    let bounds = document.pointer("/layout/bounds").and_then(Value::as_array);
    let mut shown = HashMap::new();
    for (index, bound) in indexes.iter().zip(bounds.into_iter().flatten()) {
        let node = usize::try_from(*index).ok().and_then(|at| backend.get(at));
        let edges = bound.as_array().into_iter().flatten();
        let edges: Vec<f64> = edges.filter_map(Value::as_f64).collect();
        let (Some(node), &[x, y, w, h]) = (node, edges.as_slice()) else {
            continue;
        };
        let inside = x < left + width && x + w > left && y < top + height && y + h > top;
        let empty = w <= 0.0 && h <= 0.0;
        let seen = shown.entry(*node).or_insert(false);
        *seen |= inside && !empty;
    }
    Ok(shown)
}

/// The lines that show in the viewport: an element or text whose box is in it, and the
/// sections around those. A line without a box of its own, such as one inside an iframe,
/// goes with the line it sits in.
pub(super) fn in_view(lines: Vec<Line>, visible: &HashMap<u64, bool>) -> Vec<Line> {
    let mut own = Vec::with_capacity(lines.len());
    let mut around: Vec<(usize, bool)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let inside = around.iter().take_while(|(depth, _)| *depth < line.depth);
        around.truncate(inside.count());
        let inherited = around.last().is_none_or(|(_, seen)| *seen);
        let seen = line.node.and_then(|node| visible.get(&node).copied());
        let seen = seen.unwrap_or(inherited);
        let next = lines.get(index + 1);
        let deeper = next.is_some_and(|next| next.depth > line.depth);
        own.push(seen && (line.reference.is_some() || !deeper));
        around.push((line.depth, seen));
    }
    let shown: Vec<bool> = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let below = lines.iter().zip(&own).skip(index + 1);
            let mut below = below.take_while(|(inner, _)| inner.depth > line.depth);
            own.get(index) == Some(&true) || below.any(|(_, shows)| *shows)
        })
        .collect();
    let lines = lines.into_iter().zip(shown);
    lines
        .filter_map(|(line, keep)| keep.then_some(line))
        .collect()
}
