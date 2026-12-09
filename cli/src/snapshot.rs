//! The page as compact text for an agent: every element it can act on carries a ref.
//!
//! [`take`] reads Chromium's accessibility trees; [`render`] turns them into text. Nothing here
//! runs script, in the page or anywhere else.

mod ax;
mod lines;
#[cfg(test)]
mod tests;
mod tree;

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::reference::{Ref, Tag};
use ax::FullTree;

/// How many times a snapshot is read again when the page navigates while it is read.
const ATTEMPTS: usize = 3;

/// How many iframes deep a snapshot reads. A deeper iframe shows as its `Iframe` line, and
/// `stophium frame` on its ref reads inside it.
const FRAME_LEVELS: usize = 3;

/// What `snapshot` keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Options {
    /// Only elements with a ref, one per line without nesting.
    pub(crate) interactive: bool,
    /// The most characters of element lines. Lines past it are cut and counted.
    pub(crate) max_chars: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            interactive: false,
            max_chars: 20_000,
        }
    }
}

/// What `snapshot` prints, and the refs in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rendered {
    pub(crate) text: String,
    pub(crate) refs: Vec<Labelled>,
}

/// A ref with the role and name its line shows.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// Reads the frame's accessibility tree, and those of the iframes in it, and renders them.
/// The frame is where it was after.
pub(crate) fn take(frame: &mut Frame, options: Options) -> Result<Rendered> {
    let start = frame.place.clone();
    let document = read(frame, FRAME_LEVELS);
    frame.go(start);
    Ok(render(&document?, options))
}

/// One document's accessibility tree, the tag its refs carry, and the documents of the
/// iframes in it, by the backend node id of their `<iframe>`.
struct Document {
    tree: FullTree,
    tag: Tag,
    frames: HashMap<u64, Document>,
}

/// Reads the frame's document and, `levels` iframes deep, the documents inside it. An iframe
/// that cannot be read, as when it goes away meanwhile, shows without its content.
fn read(frame: &mut Frame, levels: usize) -> Result<Document> {
    let (tree, tag) = settled(frame)?;
    let here = frame.place.clone();
    let mut frames = HashMap::new();
    for owner in tree.iframes().into_iter().filter(|_| levels > 0) {
        let inner = match frame.enter_owned(owner) {
            Ok(true) => read(frame, levels - 1).ok(),
            Ok(false) | Err(_) => None,
        };
        frame.go(here.clone());
        frames.extend(inner.map(|document| (owner, document)));
    }
    Ok(Document { tree, tag, frames })
}

/// The frame's accessibility tree and the tag of the document it is from. Reads again when
/// the frame navigates meanwhile, so every ref carries the tag of the document it came from.
fn settled(frame: &mut Frame) -> Result<(FullTree, Tag)> {
    for _ in 0..ATTEMPTS {
        let before = frame.loader()?;
        let tree = frame.connection.call_as(
            "Accessibility.getFullAXTree",
            json!({"frameId": frame.place.id}),
            Some(&frame.place.session),
        )?;
        if frame.loader()? == before {
            return Ok((tree, Tag::of(&before, frame.in_main())));
        }
    }
    Err(Failure::maybe_ran(
        Code::Navigation,
        "the page kept navigating while the snapshot read it",
    ))
}

/// The one step from Chromium's trees to text: each of `document`'s trees is an
/// `Accessibility.getFullAXTree` reply. Replace this to change how pages read.
fn render(document: &Document, options: Options) -> Rendered {
    let mut page = tree::read(document);
    if options.interactive {
        page.keep_interactive();
    }
    page.cap(options.max_chars);
    let refs = page
        .nodes
        .iter()
        .filter_map(|node| {
            Some(Labelled {
                reference: node.reference?,
                role: node.role.clone(),
                name: node.name.clone(),
            })
        })
        .collect();
    Rendered {
        text: page.to_string().trim_end().to_owned(),
        refs,
    }
}
