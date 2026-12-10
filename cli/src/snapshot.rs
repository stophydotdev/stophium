//! The page as compact text for an agent: every element it can act on carries a ref.
//!
//! [`take`] reads Chromium's accessibility trees, and what the DOM says about which nodes take
//! clicks and scroll; [`render`] turns them into text. Nothing here runs script in the page.

mod ax;
mod dom;
#[cfg(test)]
pub(crate) mod tests;
mod tree;

use std::collections::HashMap;
use std::fmt;

use serde_json::{Value, json};

use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::reference::{Ref, Tag};
pub(crate) use ax::AxNode;
use ax::{FullTree, NAME_CHARS, URL_CHARS, clip};

/// How many times a snapshot is read again when the page navigates while it is read.
const ATTEMPTS: usize = 3;

/// How many iframes deep a snapshot reads. A deeper iframe shows as its `Iframe` line, and
/// `stophium frame` on its ref reads inside it.
const FRAME_LEVELS: usize = 3;

/// The most characters of element lines `snapshot` prints unless told otherwise.
pub(crate) const MAX_CHARS: usize = 20_000;

/// What `snapshot` prints, and the refs in it.
pub(crate) struct Rendered {
    pub(crate) text: String,
    pub(crate) refs: Vec<Labelled>,
}

/// A ref with the role and name its line shows.
pub(crate) struct Labelled {
    pub(crate) reference: Ref,
    pub(crate) role: String,
    pub(crate) name: String,
}

impl Labelled {
    pub(crate) fn json(&self) -> Value {
        json!({"ref": self.reference.to_string(), "role": self.role, "name": self.name})
    }
}

/// One line of a snapshot: an element or a block of text, indented by depth. An element's
/// states come before its role. On a line with a ref, the name runs to the end of the line, or
/// to ` = ` and the value, quoted only when it could be misread ([`unmistakable`]); a line
/// without one, such as a section, quotes them, so it cannot pass for text. An element that
/// shares its role and name with another ends with ` (in ...)` and the text of its row.
///
/// ```text
/// page "Sign in" https://example.com/login
/// # Sign in
/// form
///   @12kqv required textbox Email = ada@example.com
///   @14kqv checked checkbox Remember me
///   @15kqv button Continue
/// ```
struct Line {
    /// How many sections, such as `form` or `navigation`, and elements this one is inside.
    depth: usize,
    /// Only elements an agent can act on have one.
    reference: Option<Ref>,
    /// Chromium's role, such as `button` or `heading`; `text` for a block of text.
    role: String,
    /// The accessible name, or the words of a `text` line.
    name: String,
    /// The current value of an input, select or slider.
    value: Option<String>,
    /// States Chromium reports, such as `checked` or `level=2`.
    states: Vec<String>,
    /// The text of the list item, table row or article the element is in, shown when another
    /// element has its role and name.
    row: Option<String>,
    /// An empty field's placeholder, when its name comes from elsewhere: it often says what
    /// the field wants, as "Type an address, then press Enter".
    placeholder: Option<String>,
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:width$}", "", width = self.depth * 2)?;
        if self.role == "text" {
            return f.write_str(&self.name);
        }
        if self.role == "heading" && self.reference.is_none() {
            let mut level = self.states.iter();
            let level = level.find_map(|state| state.strip_prefix("level=")?.parse().ok());
            let hashes = "#".repeat(level.unwrap_or(2_usize).clamp(1, 6));
            return write!(f, "{hashes} {}", self.name);
        }
        if let Some(reference) = self.reference {
            write!(f, "{reference} ")?;
        }
        for state in &self.states {
            write!(f, "{state} ")?;
        }
        f.write_str(&self.role)?;
        let shown = |text: &str| match self.reference {
            Some(_) => unmistakable(text),
            None => format!("{text:?}"),
        };
        if !self.name.is_empty() {
            write!(f, " {}", shown(&self.name))?;
        }
        if let Some(value) = &self.value {
            write!(f, " = {}", shown(value))?;
        }
        if let Some(placeholder) = &self.placeholder {
            write!(f, " (placeholder: {placeholder})")?;
        }
        if let Some(row) = &self.row {
            write!(f, " (in {row})")?;
        }
        Ok(())
    }
}

/// A name or value at the end of a line, bare, or quoted when it could be misread: when it
/// holds ` = ` or ends in ` =`, so it could pass for a name and a value; starts with `=`, as a
/// value after no name does; starts with a quote, as a quoted name does; or has a line break
/// (U+2028 and U+2029 included) or spaces at either end.
pub(crate) fn unmistakable(text: &str) -> String {
    let unclear = text.contains(" = ")
        || text.ends_with(" =")
        || text.starts_with(['=', '"'])
        || text.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        || text.trim() != text;
    if unclear {
        format!("{text:?}")
    } else {
        text.to_owned()
    }
}

/// Reads the frame's accessibility tree, and those of the iframes in it, and renders them.
/// With `interactive`, only elements with a ref, one per line without nesting. Lines past
/// `max_chars` characters are cut and counted. The frame is where it was after.
pub(crate) fn take(frame: &mut Frame, interactive: bool, max_chars: usize) -> Result<Rendered> {
    let start = frame.place.clone();
    let document = read(frame, FRAME_LEVELS);
    frame.go(start);
    Ok(render(&document?, interactive, max_chars))
}

/// The words of every text node in the frame's document, a space apart.
pub(crate) fn words(frame: &mut Frame) -> Result<String> {
    let tree = full_tree(frame)?;
    let words = tree.nodes.iter().filter(|node| node.role() == "StaticText");
    Ok(words.map(AxNode::raw_text).collect::<Vec<_>>().join(" "))
}

/// The frame's accessibility tree, its nodes in page order.
pub(crate) fn full_tree(frame: &mut Frame) -> Result<FullTree> {
    let params = json!({"frameId": frame.place.id});
    let session = Some(frame.place.session.as_str());
    frame
        .connection
        .call_as("Accessibility.getFullAXTree", params, session)
}

/// One document's accessibility tree, the tag its refs carry, what the DOM says about its
/// nodes, and the documents of the iframes in it, by the backend node id of their `<iframe>`.
struct Document {
    tree: FullTree,
    tag: Tag,
    dom: dom::Dom,
    frames: HashMap<u64, Document>,
}

/// Reads the frame's document and, `levels` iframes deep, the documents inside it. An iframe
/// that cannot be read, as when it goes away meanwhile, shows without its content. Reads
/// again when the frame navigates meanwhile, so every ref carries the tag of the document it
/// came from.
fn read(frame: &mut Frame, levels: usize) -> Result<Document> {
    let mut settled = None;
    for _ in 0..ATTEMPTS {
        let before = frame.loader()?;
        let tree = full_tree(frame)?;
        if frame.loader()? == before {
            settled = Some((tree, Tag::of(&before, frame.in_main())));
            break;
        }
    }
    let Some((tree, tag)) = settled else {
        return Err(Failure::maybe_ran(
            Code::Navigation,
            "the page kept navigating while the snapshot read it",
        ));
    };
    let dom = dom::read(frame).unwrap_or_default();
    let here = frame.place.clone();
    let mut frames = HashMap::new();
    let owners = tree.nodes.iter();
    let owners = owners.filter(|node| levels > 0 && !node.ignored && node.role() == "Iframe");
    for owner in owners.filter_map(|node| node.backend_dom_node_id) {
        let entered = frame.enter_owned(owner).ok().filter(|entered| *entered);
        let inner = entered.and_then(|_| read(frame, levels - 1).ok());
        frame.go(here.clone());
        frames.extend(inner.map(|document| (owner, document)));
    }
    Ok(Document {
        tree,
        tag,
        dom,
        frames,
    })
}

/// The one step from Chromium's trees to text. Replace this to change how pages read.
fn render(document: &Document, interactive: bool, max_chars: usize) -> Rendered {
    let root = document.tree.nodes.first();
    let title = root.map_or_default(|root| clip(&root.name(), NAME_CHARS));
    let url = root.and_then(|root| root.property("url")?.as_str());
    let mut text = vec![format!(
        "page {title:?} {}",
        clip(url.unwrap_or_default(), URL_CHARS)
    )];
    let mut lines = tree::lines(document, 0);
    tree::twins(&mut lines);
    if interactive {
        lines.retain(|line| line.reference.is_some());
        for line in &mut lines {
            line.depth = 0;
        }
    }
    let mut used = 0;
    let kept = lines.iter().map(Line::to_string).take_while(|line| {
        used += line.chars().count() + 1;
        used <= max_chars
    });
    text.extend(kept);
    let cut = lines.split_off(text.len() - 1);
    if !cut.is_empty() {
        let refs = cut.iter().filter(|line| line.reference.is_some()).count();
        text.push(format!("… {} more lines cut ({refs} with refs)", cut.len()));
    }
    let refs = lines.into_iter().filter_map(|line| {
        let (role, name) = (line.role, line.name);
        Some(Labelled {
            reference: line.reference?,
            role,
            name,
        })
    });
    Rendered {
        text: text.join("\n").trim_end().to_owned(),
        refs: refs.collect(),
    }
}
