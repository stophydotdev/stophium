//! The page as compact text for an agent: every element it can act on carries a ref.
//!
//! [`take`] reads Chromium's accessibility tree; [`render`] turns it into text. Nothing here
//! runs script, in the page or anywhere else.

mod ax;
mod lines;
#[cfg(test)]
mod tests;
mod tree;

use serde_json::{Value, json};

use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::reference::{Letters, Ref, letters};
use ax::FullTree;

/// How many times a snapshot is read again when the page navigates while it is read.
const ATTEMPTS: usize = 3;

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

/// Reads the frame's accessibility tree and renders it. Reads again when the page navigated
/// meanwhile, so every ref carries the letters of the document it came from.
pub(crate) fn take(frame: &mut Frame, options: Options) -> Result<Rendered> {
    for _ in 0..ATTEMPTS {
        let before = frame.loader()?;
        let tree = frame.connection.call_as(
            "Accessibility.getFullAXTree",
            json!({"frameId": frame.id}),
            Some(&frame.session),
        )?;
        if frame.loader()? == before {
            return Ok(render(&tree, letters(&before), options));
        }
    }
    Err(Failure::maybe_ran(
        Code::Navigation,
        "the page kept navigating while the snapshot read it",
    ))
}

/// The one step from Chromium's tree to text: `tree` is an `Accessibility.getFullAXTree`
/// reply, and every ref gets `document`'s letters. Replace this to change how pages read.
fn render(tree: &FullTree, document: Letters, options: Options) -> Rendered {
    let mut page = tree::read(tree, document);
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
