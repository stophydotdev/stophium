//! The list item, table row or article a control is in, whose text tells it apart from the
//! same control in the other rows, as each row's Delete button.

use std::collections::HashMap;

use super::{Line, Reader, Scope, listed};
use crate::snapshot::ax::{AxNode, clip, squash};

/// Roles that hold one item of a list each.
const ROWS: &str = "LayoutTableRow article listitem row";

/// How much of its row's text a control shows.
const ROW_CHARS: usize = 40;

impl Reader<'_> {
    /// `scope` with `node` as the row, when it holds one item of a list.
    pub(super) fn in_row<'s>(node: &'s AxNode, scope: Scope<'s>) -> Scope<'s> {
        let row = listed(ROWS, node.role()).then_some(node).or(scope.row);
        Scope { row, ..scope }
    }

    /// The words of `row` outside `control`, clipped.
    pub(super) fn row_text(&self, row: &AxNode, control: &AxNode) -> String {
        let mut words = String::new();
        self.outside(row, control, &mut words);
        clip(&squash(&words), ROW_CHARS)
    }

    fn outside(&self, node: &AxNode, control: &AxNode, words: &mut String) {
        let others = self
            .children(node)
            .filter(|child| child.node_id != control.node_id);
        for child in others.filter(|child| !child.ignored || child.role() != "StaticText") {
            match child.role() {
                "StaticText" => words.extend([" ", child.raw_text().as_str()]),
                _ => self.outside(child, control, words),
            }
        }
    }
}

/// Keeps the row of each line whose role and name another line with a ref shares; drops it
/// from the rest, which need none.
pub(in crate::snapshot) fn twins(lines: &mut [Line]) {
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    for line in lines.iter().filter(|line| line.reference.is_some()) {
        *seen
            .entry((line.role.clone(), line.name.clone()))
            .or_default() += 1;
    }
    for line in lines {
        let key = (line.role.clone(), line.name.clone());
        if seen.get(&key).is_none_or(|count| *count < 2) || line.row.as_deref() == Some("") {
            line.row = None;
        }
    }
}
