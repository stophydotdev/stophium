//! The page as compact text for an agent: every element it can act on carries a [`Ref`].

mod ax;
mod reference;
#[cfg(test)]
mod tests;
mod tree;

use std::fmt;

use serde_json::{Value, json};

pub use reference::{ParseRefError, Rect, Ref};

use crate::error::{Error, Result};
use crate::page::Page;

/// How many times a snapshot is retried when the page navigates while it is read.
const ATTEMPTS: usize = 3;

/// What [`Page::snapshot_with`] keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotOptions {
    /// Keep only elements with a ref, one per line without nesting, like `snapshot -i`.
    pub interactive_only: bool,
    /// The most characters of element lines. Lines past it are cut and counted in
    /// [`Snapshot::cut`]; the page line and the cut note come on top.
    pub max_chars: usize,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            interactive_only: false,
            max_chars: 20_000,
        }
    }
}

/// The page read from Chromium's accessibility tree, in page order.
///
/// `Display` renders one line per node, indented by depth:
///
/// ```text
/// page "Sign in" https://example.com/login
/// # Sign in
/// form
///   @e12kqv textbox "Email" = "ada@example.com" required
///   @e14kqv checkbox "Remember me" checked
///   @e15kqv button "Continue"
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The page's title.
    pub title: String,
    /// The page's address.
    pub url: String,
    /// The lines that fit in [`SnapshotOptions::max_chars`].
    pub nodes: Vec<SnapshotNode>,
    /// How many lines the size cap left out.
    pub cut_lines: usize,
    /// How many of the lines left out had a ref.
    pub cut_refs: usize,
}

/// One line of a [`Snapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotNode {
    /// How many sections, such as `form` or `navigation`, and elements this one is inside.
    pub depth: usize,
    /// The handle to act on this element with. Only interactive elements have one.
    pub reference: Option<Ref>,
    /// Chromium's role, such as `button`, `heading` or `combobox`; `text` for a block of text.
    pub role: String,
    /// The accessible name, or the words of a `text` line. Long text is trimmed with `…`.
    pub name: String,
    /// The current value of an input, select or slider.
    pub value: Option<String>,
    /// Checked, expanded, disabled and the like.
    pub states: Vec<ElementState>,
}

/// A state Chromium reports for an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementState {
    /// A ticked checkbox, radio or switch.
    Checked,
    /// A checkbox, radio or switch that is not ticked.
    Unchecked,
    /// A checkbox or toggle button that is partly on.
    Mixed,
    /// A toggle button that is on.
    Pressed,
    /// Its popup, menu or section is open.
    Expanded,
    /// Its popup, menu or section is closed.
    Collapsed,
    /// A chosen option, tab or row.
    Selected,
    /// It does not accept input.
    Disabled,
    /// It has keyboard focus.
    Focused,
    /// A form field that must be filled.
    Required,
    /// A field that shows a value but cannot be edited.
    Readonly,
    /// A form field whose value fails validation.
    Invalid,
    /// The outline level of a heading or tree item.
    Level(u32),
}

impl Page<'_> {
    /// The page as text with refs, with [`SnapshotOptions::default`].
    ///
    /// # Errors
    ///
    /// As [`Page::snapshot_with`].
    pub fn snapshot(&self) -> Result<Snapshot> {
        self.snapshot_with(SnapshotOptions::default())
    }

    /// The page as text with refs. It runs no JavaScript, in the page or anywhere else.
    ///
    /// Covers the main frame: an iframe shows as one `Iframe` line, without its content.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is gone, [`Error::Page`] when the page keeps
    /// navigating while it is read.
    pub fn snapshot_with(&self, options: SnapshotOptions) -> Result<Snapshot> {
        let (document, tree) = (0..ATTEMPTS)
            .find_map(|_| self.settled_tree().transpose())
            .unwrap_or_else(|| {
                Err(Error::Page(
                    "the page kept navigating while the snapshot read it".to_owned(),
                ))
            })?;
        let mut snapshot = tree::read(&tree, document)?;
        if options.interactive_only {
            snapshot.keep_interactive();
        }
        snapshot.cap(options.max_chars);
        Ok(snapshot)
    }

    /// The main frame's accessibility tree and the document it was read from, or `None`
    /// when the page navigated meanwhile.
    fn settled_tree(&self) -> Result<Option<([u8; 3], Value)>> {
        let before = self.loader()?;
        let tree = self.call(
            "Accessibility.getFullAXTree",
            json!({"frameId": self.frame}),
        )?;
        let settled = self.loader()? == before;
        Ok(settled.then(|| (reference::document(&before), tree)))
    }

    /// The id of the main frame's current document. Every navigation to a new document
    /// changes it.
    fn loader(&self) -> Result<String> {
        let tree = self.call("Page.getFrameTree", json!({}))?;
        tree.pointer("/frameTree/frame/loaderId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Error::Page("Page.getFrameTree returned no loaderId".to_owned()))
    }
}

impl Snapshot {
    fn keep_interactive(&mut self) {
        self.nodes.retain(|node| node.reference.is_some());
        self.nodes.iter_mut().for_each(|node| node.depth = 0);
    }

    fn cap(&mut self, max_chars: usize) {
        let mut used = 0;
        let kept = self
            .nodes
            .iter()
            .take_while(|node| {
                used += node.to_string().chars().count() + 1;
                used <= max_chars
            })
            .count();
        let cut = self.nodes.split_off(kept);
        self.cut_lines = cut.len();
        self.cut_refs = cut.iter().filter(|node| node.reference.is_some()).count();
    }
}

impl fmt::Display for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "page {:?} {}", self.title, self.url)?;
        for node in &self.nodes {
            writeln!(f, "{node}")?;
        }
        if self.cut_lines > 0 {
            writeln!(
                f,
                "… {} more lines cut ({} with refs)",
                self.cut_lines, self.cut_refs
            )?;
        }
        Ok(())
    }
}

impl fmt::Display for SnapshotNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:width$}", "", width = self.depth * 2)?;
        match self.role.as_str() {
            "text" => return f.write_str(&self.name),
            "heading" if self.reference.is_none() => {
                return write!(f, "{} {}", "#".repeat(self.level()), self.name);
            }
            _ => {}
        }
        if let Some(reference) = self.reference {
            write!(f, "{reference} ")?;
        }
        f.write_str(&self.role)?;
        if !self.name.is_empty() {
            write!(f, " {:?}", self.name)?;
        }
        if let Some(value) = &self.value {
            write!(f, " = {value:?}")?;
        }
        self.states
            .iter()
            .try_for_each(|state| write!(f, " {state}"))
    }
}

impl SnapshotNode {
    fn level(&self) -> usize {
        self.states
            .iter()
            .copied()
            .find_map(level)
            .unwrap_or(2)
            .clamp(1, 6)
    }
}

fn level(state: ElementState) -> Option<usize> {
    if let ElementState::Level(level) = state {
        usize::try_from(level).ok()
    } else {
        None
    }
}

impl fmt::Display for ElementState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let word = match self {
            Self::Checked => "checked",
            Self::Unchecked => "unchecked",
            Self::Mixed => "mixed",
            Self::Pressed => "pressed",
            Self::Expanded => "expanded",
            Self::Collapsed => "collapsed",
            Self::Selected => "selected",
            Self::Disabled => "disabled",
            Self::Focused => "focused",
            Self::Required => "required",
            Self::Readonly => "readonly",
            Self::Invalid => "invalid",
            Self::Level(level) => return write!(f, "level={level}"),
        };
        f.write_str(word)
    }
}
