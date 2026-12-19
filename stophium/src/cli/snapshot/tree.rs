use std::collections::HashMap;

use super::ax::{AxNode, NAME_CHARS, TEXT_CHARS, clip, said, squash, text_line};
use super::{Document, Line};
use crate::cdp::reference::Ref;

const CONTROLS: &str = "Iframe button checkbox combobox link listbox menuitem menuitemcheckbox \
    menuitemradio option radio searchbox slider spinbutton switch tab textbox treeitem";

const SECTIONS: &str = "Iframe alertdialog banner complementary contentinfo dialog form main \
    menu menubar navigation region search tablist tabpanel toolbar tree";

const INLINE: &str = "abbr code deletion emphasis insertion mark strong subscript superscript time";

const CELLS: &str = "LayoutTableCell cell columnheader gridcell rowheader";

/// Native inputs whose children are the browser's own widget parts.
const NATIVE_INPUTS: &str = "Date DateTime InputTime";

const OPTIONS_SHOWN: usize = 10;

fn listed(list: &str, role: &str) -> bool {
    list.split_whitespace().any(|listed| listed == role)
}

pub(super) fn lines(document: &Document, depth: usize) -> Vec<Line> {
    let nodes = document
        .tree
        .nodes
        .iter()
        .map(|node| (node.node_id.as_str(), node))
        .collect();
    let mut reader = Reader {
        nodes,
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

struct Reader<'t> {
    nodes: HashMap<&'t str, &'t AxNode>,
    document: &'t Document,
    lines: Vec<Line>,
    text: String,
    text_depth: usize,
}

#[derive(Clone, Copy, Default)]
struct Scope<'s> {
    depth: usize,
    inside: &'s str,
    in_text: bool,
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
        if !said(&words, scope.inside) {
            self.text_depth = scope.depth;
            self.text.push_str(&words);
        }
    }

    fn element(&mut self, node: &'t AxNode, scope: Scope<'_>) {
        let (role, name) = (node.role(), node.name());
        if node.ignored {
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

    fn reference(&self, node: &AxNode, name: &str, scope: Scope<'_>) -> Option<Ref> {
        let role = node.role();
        let content = (!name.is_empty() && !said(name, scope.inside))
            || node.has_value()
            || node.property("editable").is_some();
        let acts = listed(CONTROLS, role) || (role != "RootWebArea" && node.focusable() && content);
        let document = self.document.tag;
        node.backend_dom_node_id
            .filter(|_| acts)
            .map(|node| Ref { node, document })
    }

    fn control(&mut self, node: &'t AxNode, reference: Ref, scope: Scope<'_>) {
        let mut control = node.line(Some(reference), scope.depth);
        if control.name.is_empty() {
            control.name = clip(&self.description(node), NAME_CHARS);
        }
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
            self.visit_children(
                node,
                Scope {
                    depth,
                    inside: &inside,
                    ..scope
                },
            );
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

    fn description(&self, node: &'t AxNode) -> String {
        let own = node.description();
        if !own.is_empty() {
            return own;
        }
        let mut inner = self.children(node).map(|child| self.description(child));
        inner.find(|inner| !inner.is_empty()).unwrap_or_default()
    }

    fn flush(&mut self) {
        let words = squash(&self.text);
        self.text.clear();
        if words.chars().any(char::is_alphanumeric) {
            self.lines
                .push(text_line(clip(&words, TEXT_CHARS), self.text_depth));
        }
    }
}
