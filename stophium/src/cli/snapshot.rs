mod ax;
#[cfg(test)]
pub(crate) mod tests;
mod tree;

use std::collections::HashMap;
use std::fmt;

use serde_json::{Value, json};

use crate::cdp::frame::Frame;
use crate::cdp::reference::{Ref, Tag};
use crate::failure::{Code, Failure, Result};
pub(crate) use ax::AxNode;
use ax::{FullTree, NAME_CHARS, URL_CHARS, clip};

const ATTEMPTS: usize = 3;

const FRAME_LEVELS: usize = 3;

pub(crate) const MAX_CHARS: usize = 20_000;

pub(crate) struct Rendered {
    pub(crate) text: String,
    pub(crate) refs: Vec<Labelled>,
}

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

struct Line {
    depth: usize,
    reference: Option<Ref>,
    role: String,
    name: String,
    value: Option<String>,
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

pub(crate) fn take(frame: &mut Frame, interactive: bool, max_chars: usize) -> Result<Rendered> {
    let start = frame.place.clone();
    let document = read(frame, FRAME_LEVELS);
    frame.go(start);
    Ok(render(&document?, interactive, max_chars))
}

pub(crate) fn words(frame: &mut Frame) -> Result<String> {
    let tree = full_tree(frame)?;
    let words = tree.nodes.iter().filter(|node| node.role() == "StaticText");
    Ok(words.map(AxNode::raw_text).collect::<Vec<_>>().join(" "))
}

pub(crate) fn full_tree(frame: &mut Frame) -> Result<FullTree> {
    let params = json!({"frameId": frame.place.id});
    let session = Some(frame.place.session.as_str());
    frame
        .connection
        .call_as("Accessibility.getFullAXTree", params, session)
}

struct Document {
    tree: FullTree,
    tag: Tag,
    frames: HashMap<u64, Document>,
}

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
    Ok(Document { tree, tag, frames })
}

fn render(document: &Document, interactive: bool, max_chars: usize) -> Rendered {
    let root = document.tree.nodes.first();
    let title = root.map_or_default(|root| clip(&root.name(), NAME_CHARS));
    let url = root.and_then(|root| root.property("url")?.as_str());
    let mut text = vec![format!(
        "page {title:?} {}",
        clip(url.unwrap_or_default(), URL_CHARS)
    )];
    let mut lines = tree::lines(document, 0);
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
