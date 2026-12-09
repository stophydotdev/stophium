//! A snapshot as lines: one per element or block of text, indented by depth.

use std::fmt;

use crate::reference::Ref;

/// The page read from the accessibility tree, in page order.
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
pub(super) struct Page {
    pub(super) title: String,
    pub(super) url: String,
    pub(super) nodes: Vec<Line>,
    /// How many lines the size cap left out, and how many of those had a ref.
    pub(super) cut: (usize, usize),
}

/// One line of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Line {
    /// How many sections, such as `form` or `navigation`, and elements this one is inside.
    pub(super) depth: usize,
    /// Only elements an agent can act on have one.
    pub(super) reference: Option<Ref>,
    /// Chromium's role, such as `button` or `heading`; `text` for a block of text.
    pub(super) role: String,
    /// The accessible name, or the words of a `text` line.
    pub(super) name: String,
    /// The current value of an input, select or slider.
    pub(super) value: Option<String>,
    pub(super) states: Vec<ElementState>,
}

/// A state Chromium reports for an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ElementState {
    Checked,
    Unchecked,
    Mixed,
    Pressed,
    Expanded,
    Collapsed,
    Selected,
    Disabled,
    Focused,
    Required,
    Readonly,
    Invalid,
    /// The outline level of a heading or tree item.
    Level(u32),
}

impl Page {
    pub(super) fn keep_interactive(&mut self) {
        self.nodes.retain(|node| node.reference.is_some());
        self.nodes.iter_mut().for_each(|node| node.depth = 0);
    }

    /// Keeps whole lines up to `max_chars` and counts the rest.
    pub(super) fn cap(&mut self, max_chars: usize) {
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
        self.cut = (
            cut.len(),
            cut.iter().filter(|node| node.reference.is_some()).count(),
        );
    }
}

impl fmt::Display for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "page {:?} {}", self.title, self.url)?;
        for node in &self.nodes {
            writeln!(f, "{node}")?;
        }
        let (lines, refs) = self.cut;
        if lines > 0 {
            writeln!(f, "… {lines} more lines cut ({refs} with refs)")?;
        }
        Ok(())
    }
}

impl fmt::Display for Line {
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

impl Line {
    fn level(&self) -> usize {
        self.states
            .iter()
            .find_map(|state| match state {
                ElementState::Level(level) => usize::try_from(*level).ok(),
                ElementState::Checked
                | ElementState::Unchecked
                | ElementState::Mixed
                | ElementState::Pressed
                | ElementState::Expanded
                | ElementState::Collapsed
                | ElementState::Selected
                | ElementState::Disabled
                | ElementState::Focused
                | ElementState::Required
                | ElementState::Readonly
                | ElementState::Invalid => None,
            })
            .unwrap_or(2)
            .clamp(1, 6)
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
