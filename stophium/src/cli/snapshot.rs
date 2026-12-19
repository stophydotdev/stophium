//! The page as compact text for an agent: every element it can act on carries a ref.
//!
//! [`take`] reads Chromium's accessibility trees; [`render`] turns them into text. Nothing here
//! runs script, in the page or anywhere else.

mod ax;
pub(crate) mod diff;
mod region;
#[cfg(test)]
pub(crate) mod tests;
mod tree;

use std::collections::HashMap;
use std::fmt;

use serde_json::{Value, json};

use crate::cdp::frame::Frame;
use crate::cdp::reference::{Ref, Tag};
use crate::cdp::target::{self, Target};
use crate::failure::{Code, Failure, Result};
pub(crate) use ax::{AxNode, FullTree};
use ax::{NAME_CHARS, URL_CHARS, clip};
pub(crate) use region::{Mode, Region};

/// How many times a snapshot is read again when the page navigates while it is read.
const ATTEMPTS: usize = 3;

/// How many characters of the page's text a snapshot of only its elements starts with.
const PREVIEW_CHARS: usize = 300;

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
/// without one, such as a section, quotes them, so it cannot pass for text.
///
/// ```text
/// page "Sign in" https://example.com/login
/// # Sign in
/// form
///   @12kqv required textbox Email = ada@example.com
///   @14kqv checked checkbox Remember me
///   @15kqv button Continue
/// ```
#[derive(Clone)]
struct Line {
    /// How many sections, such as `form` or `navigation`, and elements this one is inside.
    depth: usize,
    /// Only elements an agent can act on have one.
    reference: Option<Ref>,
    /// The backend node id of the element, or of the first text in a `text` line, when it is
    /// in the document the snapshot started in.
    node: Option<u64>,
    /// Chromium's role, such as `button` or `heading`; `text` for a block of text.
    role: String,
    /// The accessible name, or the words of a `text` line.
    name: String,
    /// The current value of an input, select or slider.
    value: Option<String>,
    /// States Chromium reports, such as `checked` or `level=2`.
    states: Vec<String>,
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
    let mode = Mode::whole(interactive, max_chars);
    Ok(page(frame, &mode, None)?.render(&mode))
}

/// A snapshot read but not yet printed: its `page` line, every line of the page, and the tag
/// of the document it read, which changes on every navigation.
pub(crate) struct Page {
    head: String,
    lines: Vec<Line>,
    pub(crate) document: Tag,
}

/// Reads the frame's accessibility tree, and those of the iframes in it, as far as `mode`
/// reaches: inside the element it names, in the main content, in the viewport. `first` is a
/// tree of the frame's document already read, with the document it came from, used when the
/// frame still shows that document. The frame is where it was after.
pub(crate) fn page(
    frame: &mut Frame,
    mode: &Mode,
    first: Option<(String, FullTree)>,
) -> Result<Page> {
    let start = frame.place.clone();
    let page = scoped(frame, mode, first);
    frame.go(start);
    page
}

fn scoped(frame: &mut Frame, mode: &Mode, first: Option<(String, FullTree)>) -> Result<Page> {
    let within = mode.within.as_deref().map(Target::parse).transpose()?;
    let within = within
        .map(|within| target::find(frame, &within))
        .transpose()?;
    let first = first.filter(|_| within.is_none());
    let document = read(frame, FRAME_LEVELS, first)?;
    let main = || region::main(&document.tree).filter(|_| mode.has(Region::Main));
    let root = within.map(|element| element.node).or_else(main);
    let mut lines = tree::lines(&document, 0, root);
    if mode.has(Region::Viewport) {
        lines = region::in_view(lines, &region::visible(frame)?);
    }
    let top = document.tree.nodes.first();
    let title = top.map_or_default(|top| clip(&top.name(), NAME_CHARS));
    let url = top.and_then(|top| top.property("url")?.as_str());
    let url = clip(url.unwrap_or_default(), URL_CHARS);
    Ok(Page {
        head: format!("page {title:?} {url}"),
        lines,
        document: document.tag,
    })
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

/// One document's accessibility tree, the tag its refs carry, and the documents of the
/// iframes in it, by the backend node id of their `<iframe>`.
struct Document {
    tree: FullTree,
    tag: Tag,
    frames: HashMap<u64, Document>,
}

/// Reads the frame's document and, `levels` iframes deep, the documents inside it. An iframe
/// that cannot be read, as when it goes away meanwhile, shows without its content. Reads
/// again when the frame navigates meanwhile, so every ref carries the tag of the document it
/// came from.
fn read(frame: &mut Frame, levels: usize, first: Option<(String, FullTree)>) -> Result<Document> {
    let mut settled = None;
    if let Some((loader, tree)) = first
        && frame.loader()? == loader
    {
        settled = Some((tree, Tag::of(&loader, frame.in_main())));
    }
    for _ in 0..ATTEMPTS * usize::from(settled.is_none()) {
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
    let here = frame.place.clone();
    let mut frames = HashMap::new();
    let owners = tree.nodes.iter();
    let owners = owners.filter(|node| levels > 0 && !node.ignored && node.role() == "Iframe");
    for owner in owners.filter_map(|node| node.backend_dom_node_id) {
        let entered = frame.enter_owned(owner).ok().filter(|entered| *entered);
        let inner = entered.and_then(|_| read(frame, levels - 1, None).ok());
        frame.go(here.clone());
        frames.extend(inner.map(|document| (owner, document)));
    }
    Ok(Document { tree, tag, frames })
}

impl Page {
    /// The start of what the page says, its headings and text, for a snapshot of only its
    /// elements: enough to know what the page is without `read`.
    fn preview(&self) -> Option<String> {
        let said = self.lines.iter().filter(|line| {
            line.reference.is_none() && matches!(line.role.as_str(), "text" | "heading")
        });
        let said = said
            .map(|line| line.name.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        (!said.is_empty()).then(|| format!("text: {}", clip(&said, PREVIEW_CHARS)))
    }

    /// The one step from Chromium's trees to text. Replace this to change how pages read.
    pub(crate) fn render(&self, mode: &Mode) -> Rendered {
        let (interactive, max_chars) = (mode.has(Region::Interactive), mode.max_chars);
        let mut text = vec![self.head.clone()];
        let flat = |line: &Line| Line {
            depth: 0,
            ..line.clone()
        };
        let mut lines: Vec<Line> = if interactive {
            let refs = self.lines.iter().filter(|line| line.reference.is_some());
            refs.map(flat).collect()
        } else {
            self.lines.clone()
        };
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
        if interactive && let Some(preview) = self.preview() {
            text.insert(1, preview);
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
}
