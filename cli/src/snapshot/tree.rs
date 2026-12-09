//! Reads `Accessibility.getFullAXTree` into snapshot lines.

use std::collections::HashMap;

use serde_json::Value;

use super::Document;
use super::ax::{AxNode, NAME_CHARS, TEXT_CHARS, URL_CHARS, clip, line, said, squash, text_line};
use super::lines::{Line, Page};
use crate::reference::Ref;

/// Roles an agent acts on. Each gets a ref; an `Iframe`'s ref is what `stophium frame` takes,
/// and its document's lines follow it.
const CONTROLS: &[&str] = &[
    "Iframe",
    "button",
    "checkbox",
    "combobox",
    "link",
    "listbox",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "searchbox",
    "slider",
    "spinbutton",
    "switch",
    "tab",
    "textbox",
    "treeitem",
];

/// Roles shown as their own line, with the lines inside them nested one level deeper.
const SECTIONS: &[&str] = &[
    "Iframe",
    "alertdialog",
    "banner",
    "complementary",
    "contentinfo",
    "dialog",
    "form",
    "main",
    "menu",
    "menubar",
    "navigation",
    "region",
    "search",
    "tablist",
    "tabpanel",
    "toolbar",
    "tree",
];

/// Inline roles: their text runs on with the text around them.
const INLINE: &[&str] = &[
    "abbr",
    "code",
    "deletion",
    "emphasis",
    "insertion",
    "mark",
    "strong",
    "subscript",
    "superscript",
    "time",
];

/// Table cells: a row's cells share one line, a space apart.
const CELLS: &[&str] = &[
    "LayoutTableCell",
    "cell",
    "columnheader",
    "gridcell",
    "rowheader",
];

/// Native inputs whose children are the browser's own widget parts.
const NATIVE_INPUTS: &[&str] = &["Date", "DateTime", "InputTime"];

/// A native `<select>` lists this many options and counts the rest.
const OPTIONS_SHOWN: usize = 10;

/// Reads a document into a snapshot of every line, with the documents of its iframes nested
/// under their `Iframe` lines.
pub(super) fn read(document: &Document) -> Page {
    let mut reader = Reader::new(document);
    let root = document.tree.nodes.first();
    if let Some(root) = root {
        reader.visit(root, Scope::default());
    }
    reader.flush();
    Page {
        title: root.map_or_default(|root| clip(&root.name(), NAME_CHARS)),
        url: root
            .and_then(|root| root.property("url"))
            .and_then(Value::as_str)
            .map_or_default(|url| clip(url, URL_CHARS)),
        nodes: reader.lines,
        cut: (0, 0),
    }
}

/// Walks the tree in page order and keeps the lines worth reading.
struct Reader<'t> {
    nodes: HashMap<&'t str, &'t AxNode>,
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
}

impl<'t> Reader<'t> {
    fn new(document: &'t Document) -> Self {
        Self {
            nodes: document
                .tree
                .nodes
                .iter()
                .map(|node| (node.node_id.as_str(), node))
                .collect(),
            document,
            lines: Vec::new(),
            text: String::new(),
            text_depth: 0,
        }
    }

    fn visit(&mut self, node: &'t AxNode, scope: Scope<'_>) {
        let role = node.role();
        match role {
            _ if node.ignored => {}
            "StaticText" => return self.static_text(node, scope),
            "InlineTextBox" | "ListMarker" => return,
            _ if INLINE.contains(&role) => return self.visit_children(node, scope),
            "generic" if scope.in_text && self.reference(node, &node.name(), scope).is_none() => {
                return self.visit_children(node, scope);
            }
            _ if CELLS.contains(&role) => return self.cell(node, scope),
            _ => {}
        }
        self.flush();
        self.element(node, scope);
        self.flush();
    }

    fn element(&mut self, node: &'t AxNode, scope: Scope<'_>) {
        let role = node.role();
        let name = node.name();
        if node.ignored {
            self.visit_children(node, scope);
        } else if let Some(reference) = self.reference(node, &name, scope) {
            self.control(node, reference, scope);
        } else if role == "heading" && !name.is_empty() {
            self.heading(node, &name, scope);
        } else if SECTIONS.contains(&role) || (role == "group" && !name.is_empty()) {
            self.lines.push(line(node, None, scope.depth));
            self.visit_children(
                node,
                Scope {
                    depth: scope.depth + 1,
                    inside: "",
                    ..scope
                },
            );
        } else if role == "image" && !name.is_empty() && !said(&name, scope.inside) {
            self.lines.push(line(node, None, scope.depth));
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

    fn static_text(&mut self, node: &AxNode, scope: Scope<'_>) {
        let words = node.raw_text();
        if !said(&words, scope.inside) {
            self.text_depth = scope.depth;
            self.text.push_str(&words);
        }
    }

    fn cell(&mut self, node: &'t AxNode, scope: Scope<'_>) {
        self.text.push(' ');
        self.visit_children(node, scope);
        self.text.push(' ');
    }

    fn heading(&mut self, node: &'t AxNode, name: &str, scope: Scope<'_>) {
        if !said(name, scope.inside) {
            self.lines.push(line(node, None, scope.depth));
        }
        let inside = name.to_lowercase();
        self.visit_children(
            node,
            Scope {
                inside: &inside,
                ..scope
            },
        );
    }

    /// A ref for an element an agent can act on: a control, or anything focusable that has
    /// a name the control around it does not already say, a value, or editable text.
    fn reference(&self, node: &AxNode, name: &str, scope: Scope<'_>) -> Option<Ref> {
        let role = node.role();
        let content = (!name.is_empty() && !said(name, scope.inside))
            || node.has_value()
            || node.property("editable").is_some();
        let focusable_with_content = role != "RootWebArea" && node.is("focusable") && content;
        let acts = CONTROLS.contains(&role) || focusable_with_content;
        node.backend_dom_node_id.filter(|_| acts).map(|id| Ref {
            node: id,
            document: self.document.tag,
        })
    }

    /// The control's line, which replaces the label text just before it. A field's
    /// children are its own text, so only a `<select>`'s options follow it.
    fn control(&mut self, node: &'t AxNode, reference: Ref, scope: Scope<'_>) {
        let mut control = line(node, Some(reference), scope.depth);
        if control.name.is_empty() {
            control.name = clip(&self.description(node), NAME_CHARS);
        }
        let labelled_by_last_line = self.lines.last().is_some_and(|last| {
            last.role == "text"
                && last.depth == scope.depth
                && last.name.eq_ignore_ascii_case(&control.name)
        });
        if labelled_by_last_line {
            self.lines.pop();
        }
        let inside = control.name.to_lowercase();
        let field = node.property("editable").is_some()
            || node.has_value()
            || NATIVE_INPUTS.contains(&node.role());
        self.lines.push(control);
        let children = Scope {
            depth: scope.depth + 1,
            inside: &inside,
            ..scope
        };
        let document = self.document;
        let frame = node
            .backend_dom_node_id
            .and_then(|owner| document.frames.get(&owner));
        if let Some(frame) = frame {
            self.frame(frame, children.depth);
        } else if field {
            self.select_options(node, children.depth);
        } else {
            self.visit_children(node, children);
        }
    }

    /// The lines of an iframe's document, `depth` deep under its `Iframe` line.
    fn frame(&mut self, document: &'t Document, depth: usize) {
        let mut inner = Reader::new(document);
        if let Some(root) = document.tree.nodes.first() {
            let scope = Scope {
                depth,
                ..Scope::default()
            };
            inner.visit(root, scope);
        }
        inner.flush();
        self.lines.append(&mut inner.lines);
    }

    /// The options of a native `<select>`. They sit in a popup that is not on the page, so
    /// they get no ref.
    fn select_options(&mut self, node: &'t AxNode, depth: usize) {
        let options: Vec<_> = self
            .children(node)
            .filter(|child| child.role() == "MenuListPopup")
            .flat_map(|popup| self.options(popup))
            .collect();
        self.lines.extend(
            options
                .iter()
                .take(OPTIONS_SHOWN)
                .map(|option| line(option, None, depth)),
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

    /// A `title` on the control or inside it, such as the icon in an upvote link, to name
    /// a control that has no name.
    fn description(&self, node: &'t AxNode) -> String {
        let own = node.description();
        if !own.is_empty() {
            return own;
        }
        self.children(node)
            .map(|child| self.description(child))
            .find(|description| !description.is_empty())
            .unwrap_or_default()
    }

    fn options(&self, node: &'t AxNode) -> Vec<&'t AxNode> {
        self.children(node)
            .flat_map(|child| match child.role() {
                "option" => vec![child],
                _ => self.options(child),
            })
            .collect()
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
