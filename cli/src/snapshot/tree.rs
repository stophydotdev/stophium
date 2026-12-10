//! Reads `Accessibility.getFullAXTree` into snapshot lines.

mod pointer;
mod rows;

use std::collections::{HashMap, HashSet};

use super::ax::{AxNode, NAME_CHARS, TEXT_CHARS, clip, said, squash, text_line};
use super::{Document, Line};
use crate::reference::Ref;

/// Roles an agent acts on. Each gets a ref; an `Iframe`'s ref is what `stophium frame` takes,
/// and its document's lines follow it.
const CONTROLS: &str = "Iframe button checkbox combobox link listbox menuitem menuitemcheckbox \
    menuitemradio option radio searchbox slider spinbutton switch tab textbox treeitem";

/// Roles shown as their own line, with the lines inside them nested one level deeper.
const SECTIONS: &str = "Iframe alertdialog banner complementary contentinfo dialog form main \
    menu menubar navigation region search tablist tabpanel toolbar tree";

/// Inline roles: their text runs on with the text around them.
const INLINE: &str = "abbr code deletion emphasis insertion mark strong subscript superscript time";

/// Table cells: a row's cells share one line, a space apart.
const CELLS: &str = "LayoutTableCell cell columnheader gridcell rowheader";

/// Native inputs whose children are the browser's own widget parts.
const NATIVE_INPUTS: &str = "Date DateTime InputTime";

/// A native `<select>` lists this many options and counts the rest.
const OPTIONS_SHOWN: usize = 10;

fn listed(list: &str, role: &str) -> bool {
    list.split_whitespace().any(|listed| listed == role)
}

/// The lines of `document`, `depth` deep, with the documents of its iframes nested under
/// their `Iframe` lines.
pub(super) use rows::twins;

pub(super) fn lines(document: &Document, depth: usize) -> Vec<Line> {
    let nodes = document
        .tree
        .nodes
        .iter()
        .map(|node| (node.node_id.as_str(), node))
        .collect();
    let listed = document.tree.nodes.iter();
    let mut reader = Reader {
        nodes,
        listed: listed.filter_map(|node| node.backend_dom_node_id).collect(),
        in_control: 0,
        document,
        lines: Vec::new(),
        text: String::new(),
        text_depth: 0,
    };
    if let Some(root) = document.tree.nodes.first() {
        reader.visit(
            root,
            Scope {
                depth,
                ..Scope::default()
            },
        );
    }
    reader.flush();
    reader.lines
}

/// Walks the tree in page order and keeps the lines worth reading.
struct Reader<'t> {
    nodes: HashMap<&'t str, &'t AxNode>,
    /// The backend node id of each node in the tree.
    listed: HashSet<u64>,
    /// How many controls, such as links and buttons, the nodes being read are inside.
    in_control: usize,
    document: &'t Document,
    lines: Vec<Line>,
    text: String,
    text_depth: usize,
}

/// Where a node sits.
#[derive(Clone, Copy, Default)]
struct Scope<'s> {
    depth: usize,
    /// The lowercased name of the heading or control around it, whose words its text does
    /// not repeat.
    inside: &'s str,
    /// Its parent holds text itself, so a `generic` here is an inline `<span>`, not a block.
    in_text: bool,
    /// The list item, table row or article it is in.
    row: Option<&'s AxNode>,
}

impl<'t> Reader<'t> {
    fn visit(&mut self, node: &'t AxNode, scope: Scope<'_>) {
        let role = node.role();
        match role {
            _ if node.ignored => {}
            "StaticText" => return self.static_text(node, scope),
            "InlineTextBox" | "ListMarker" => return,
            _ if listed(INLINE, role) => return self.visit_children(node, scope),
            "generic" if scope.in_text && self.reference(node, &node.name(), scope).is_none() => {
                return self.visit_children(node, scope);
            }
            _ if listed(CELLS, role) => {
                self.text.push(' ');
                self.visit_children(node, scope);
                return self.text.push(' ');
            }
            _ => {}
        }
        self.flush();
        self.element(node, scope);
        self.flush();
    }

    fn static_text(&mut self, node: &AxNode, scope: Scope<'_>) {
        let words = node.raw_text();
        if let Some(holder) = self.held(node) {
            self.held_text(&words, holder, scope.depth);
        } else if !said(&words, scope.inside) {
            self.text_depth = scope.depth;
            self.text.push_str(&words);
        }
    }

    /// The node's lines and those inside it. A section with no name and nothing inside to read
    /// is left out.
    fn element(&mut self, node: &'t AxNode, scope: Scope<'_>) {
        let scope = Self::in_row(node, scope);
        let (role, name) = (node.role(), node.name());
        if node.ignored && !self.clickable(node) {
            self.visit_children(node, scope);
        } else if let Some(reference) = self.reference(node, &name, scope) {
            self.control(node, reference, scope);
        } else if role == "heading" && !name.is_empty() {
            let shown = !said(&name, scope.inside);
            self.lines
                .extend(shown.then(|| node.line(None, scope.depth)));
            let inside = name.to_lowercase();
            self.visit_children(
                node,
                Scope {
                    inside: &inside,
                    ..scope
                },
            );
        } else if listed(SECTIONS, role) || (role == "group" && !name.is_empty()) {
            self.lines.push(node.line(None, scope.depth));
            let section = self.lines.len();
            self.visit_children(
                node,
                Scope {
                    depth: scope.depth + 1,
                    inside: "",
                    ..scope
                },
            );
            self.flush();
            let empty = name.is_empty() && self.lines.len() == section;
            self.lines.truncate(self.lines.len() - usize::from(empty));
        } else if role == "image" && !name.is_empty() && !said(&name, scope.inside) {
            self.lines.push(node.line(None, scope.depth));
        } else {
            self.visit_children(node, scope);
        }
    }

    fn visit_children(&mut self, node: &'t AxNode, scope: Scope<'_>) {
        let children: Vec<_> = self.children(node).collect();
        let in_text = children
            .iter()
            .any(|child| child.role() == "StaticText" && !child.ignored);
        for child in children {
            self.visit(child, Scope { in_text, ..scope });
        }
    }

    fn children(&self, node: &'t AxNode) -> impl Iterator<Item = &'t AxNode> {
        node.child_ids
            .iter()
            .filter_map(|id| self.nodes.get(id.as_str()).copied())
    }

    /// A ref for an element an agent can act on: a control, anything focusable that has a name
    /// the control around it does not already say, a value, or editable text, and what takes
    /// clicks or scrolls by what the DOM says.
    fn reference(&self, node: &AxNode, name: &str, scope: Scope<'_>) -> Option<Ref> {
        let role = node.role();
        let content = (!name.is_empty() && !said(name, scope.inside))
            || node.has_value()
            || node.property("editable").is_some();
        let acts = listed(CONTROLS, role)
            || (role != "RootWebArea" && node.focusable() && content)
            || self.clickable(node)
            || self.scrolls(node);
        let document = self.document.tag;
        node.backend_dom_node_id
            .filter(|_| acts)
            .map(|node| Ref { node, document })
    }

    /// The control's line, which replaces the label text just before it. A field's
    /// children are its own text, so only a `<select>`'s options follow it.
    fn control(&mut self, node: &'t AxNode, reference: Ref, scope: Scope<'_>) {
        let mut control = node.line(Some(reference), scope.depth);
        if control.name.is_empty() {
            control.name = clip(&self.description(node), NAME_CHARS);
        }
        let plain = matches!(control.role.as_str(), "generic" | "none");
        if plain && self.clickable(node) {
            "clickable".clone_into(&mut control.role);
        }
        if control.name.is_empty() && control.role == "clickable" {
            control.name = self.words(node);
        }
        if self.scrolls(node) {
            control.states.insert(0, "scrollable".to_owned());
        }
        control.row = scope.row.map(|row| self.row_text(row, node));
        let label = |last: &Line| {
            last.role == "text"
                && last.depth == scope.depth
                && last.name.eq_ignore_ascii_case(&control.name)
        };
        if self.lines.last().is_some_and(label) {
            self.lines.pop();
        }
        let inside = control.name.to_lowercase();
        let field = node.property("editable").is_some()
            || node.has_value()
            || listed(NATIVE_INPUTS, node.role());
        self.lines.push(control);
        let depth = scope.depth + 1;
        let document = self.document;
        if let Some(frame) = node
            .backend_dom_node_id
            .and_then(|owner| document.frames.get(&owner))
        {
            self.lines.extend(lines(frame, depth));
        } else if field {
            self.select_options(node, depth);
        } else {
            let real = listed(CONTROLS, node.role());
            self.in_control += usize::from(real);
            self.visit_children(
                node,
                Scope {
                    depth,
                    inside: &inside,
                    ..scope
                },
            );
            self.in_control -= usize::from(real);
        }
    }

    /// The options of a native `<select>`. They sit in a popup that is not on the page, so
    /// they get no ref.
    fn select_options(&mut self, node: &'t AxNode, depth: usize) {
        let popups = self
            .children(node)
            .filter(|child| child.role() == "MenuListPopup");
        let options: Vec<_> = popups.flat_map(|popup| self.options(popup)).collect();
        self.lines.extend(
            options
                .iter()
                .take(OPTIONS_SHOWN)
                .map(|option| option.line(None, depth)),
        );
        if let Some(more) = options
            .len()
            .checked_sub(OPTIONS_SHOWN)
            .filter(|more| *more > 0)
        {
            self.lines
                .push(text_line(format!("… {more} more options"), depth));
        }
    }

    fn options(&self, node: &'t AxNode) -> Vec<&'t AxNode> {
        let each = |child: &'t AxNode| match child.role() {
            "option" => vec![child],
            _ => self.options(child),
        };
        self.children(node).flat_map(each).collect()
    }

    /// A `title` on the control or inside it, such as the icon in an upvote link, to name
    /// a control that has no name.
    fn description(&self, node: &'t AxNode) -> String {
        let own = node.description();
        if !own.is_empty() {
            return own;
        }
        let mut inner = self.children(node).map(|child| self.description(child));
        inner.find(|inner| !inner.is_empty()).unwrap_or_default()
    }

    /// Ends the text block being read. Text with no letter or digit, such as a `|`
    /// between links, is left out.
    fn flush(&mut self) {
        let words = squash(&self.text);
        self.text.clear();
        if words.chars().any(char::is_alphanumeric) {
            self.lines
                .push(text_line(clip(&words, TEXT_CHARS), self.text_depth));
        }
    }
}
