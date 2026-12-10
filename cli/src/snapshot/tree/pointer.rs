//! Nodes with no control role that take a ref anyway, by what the DOM says about them: the
//! ones a person would click because the cursor turns to a pointer over them, and the regions
//! that scroll.

use super::{CONTROLS, Line, Reader, listed};
use crate::reference::Ref;
use crate::snapshot::ax::{AxNode, clip, squash};
use crate::snapshot::dom::{Cursor, Fact};

/// How much of its text names a clickable node the accessibility tree gives no name.
const WORDS: usize = 80;

impl Reader<'_> {
    /// Whether a node with no control role takes clicks: a pointer area starts at it, it
    /// listens for clicks under a pointer, or it is one of several items of plain text in a
    /// pointer area, as the options of a custom dropdown are. Inside a control, such as the
    /// brackets of a link to a footnote, the control takes the click.
    pub(super) fn clickable(&self, node: &AxNode) -> bool {
        let fact = self.fact(node).filter(|_| self.in_control == 0);
        fact.is_some_and(|fact| match fact.cursor {
            Cursor::Starts => true,
            Cursor::Pointer => fact.listens || self.option(node),
            Cursor::Plain => false,
        })
    }

    /// Whether the node is a region whose content overflows it and scrolls.
    pub(super) fn scrolls(&self, node: &AxNode) -> bool {
        self.fact(node).is_some_and(|fact| fact.scrolls)
    }

    /// The words a clickable node with no name shows, clipped, but for those of the clickable
    /// nodes inside it, which name their own lines.
    pub(super) fn words(&self, node: &AxNode) -> String {
        let mut words = String::new();
        self.collect(node, &mut words);
        clip(&squash(&words), WORDS)
    }

    fn collect(&self, node: &AxNode, words: &mut String) {
        let text = |child: &&AxNode| child.role() == "StaticText";
        let shown = self.children(node).filter(|child| !child.ignored);
        for child in shown.filter(|child| text(child) || !self.clickable(child)) {
            match child.role() {
                "StaticText" => words.extend([" ", child.raw_text().as_str()]),
                _ => self.collect(child, words),
            }
        }
    }

    /// The element that takes clicks around a run of text, when the accessibility tree leaves
    /// it out, as it does an inline `<span>`.
    pub(super) fn held(&self, node: &AxNode) -> Option<u64> {
        let id = node.backend_dom_node_id?;
        let holder = self.document.dom.get(&id)?.holder?;
        (!self.listed.contains(&holder)).then_some(holder)
    }

    /// Gives the words a line of the clickable element `holder` that holds them, or adds them
    /// to the line it has.
    pub(super) fn held_text(&mut self, words: &str, holder: u64, depth: usize) {
        let reference = Ref {
            node: holder,
            document: self.document.tag,
        };
        let last = self
            .lines
            .last_mut()
            .filter(|line| line.reference == Some(reference));
        if let Some(line) = last.filter(|_| self.text.is_empty()) {
            line.name = clip(&squash(&format!("{} {words}", line.name)), WORDS);
            return;
        }
        self.flush();
        self.lines.push(Line {
            depth,
            reference: Some(reference),
            role: "clickable".to_owned(),
            name: clip(&squash(words), WORDS),
            value: None,
            states: Vec::new(),
            row: None,
            placeholder: None,
        });
    }

    /// What the DOM says about a node that is neither text nor a control.
    fn fact(&self, node: &AxNode) -> Option<Fact> {
        let role = node.role();
        let plain = !matches!(role, "RootWebArea" | "StaticText" | "InlineTextBox");
        let id = node
            .backend_dom_node_id
            .filter(|_| plain && !listed(CONTROLS, role))?;
        self.document.dom.get(&id).copied()
    }

    /// Whether the node holds only text, beside at least one more such node under a pointer,
    /// in a parent that neither is a control nor takes clicks itself.
    fn option(&self, node: &AxNode) -> bool {
        let text = |each: &AxNode| {
            let mut children = self
                .children(each)
                .filter(|child| !child.ignored)
                .peekable();
            children.peek().is_some() && children.all(|child| child.role() == "StaticText")
        };
        let pointed = |each: &&AxNode| {
            text(each)
                && self
                    .fact(each)
                    .is_some_and(|fact| fact.cursor != Cursor::Plain)
        };
        let parent = node.parent_id.as_deref().and_then(|id| self.nodes.get(id));
        let list = |above: &&AxNode| {
            !listed(CONTROLS, above.role())
                && !self.clickable(above)
                && self.children(above).filter(pointed).count() > 1
        };
        text(node) && parent.is_some_and(list)
    }
}
