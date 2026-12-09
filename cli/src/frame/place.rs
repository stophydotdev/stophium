//! Moving between the frames of a tab, across the processes cross-site iframes run in.

use std::collections::VecDeque;

use serde_json::{Value, json};

use super::Frame;
use crate::failure::{Code, Failure, Result};
use crate::input::Point;
use crate::reference::Tag;

/// Where one frame is: the DevTools session of the process it runs in, and the `<iframe>`s
/// on the way there from the tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) session: String,
    /// The target `session` is attached to: the tab, or the frame at the root of a process
    /// of its own. It stays the same from one command to the next, as sessions do not.
    pub(crate) target: String,
    pub(crate) id: String,
    /// A frame below its session's root frame, whose document is not the session's own.
    pub(super) inner: bool,
    /// The `<iframe>` holding each process's root frame on the way from the tab, outermost
    /// first. Empty for a frame in the tab's own process.
    pub(crate) hops: Vec<Hop>,
}

/// An `<iframe>` whose frame runs in another process than the document it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hop {
    /// The session of the process the `<iframe>` element is in.
    pub(crate) session: String,
    /// The `<iframe>` element's backend node id.
    pub(crate) owner: u64,
}

impl Place {
    pub(super) fn main(session: String, id: String) -> Self {
        Self {
            session,
            target: id.clone(),
            id,
            inner: false,
            hops: Vec::new(),
        }
    }
}

impl Frame {
    /// Moves to the frame with `id`, anywhere in the tab.
    pub(crate) fn enter(&mut self, id: &str) -> Result<()> {
        if self.seek(|frame| text(frame, "id") == Some(id))? {
            return Ok(());
        }
        Err(Failure::new(
            Code::NotFound,
            "the chosen frame is no longer on the page; `stophium frame main` goes back to the page",
        ))
    }

    /// Moves into the frame that the `<iframe>` element `owner`, in the current frame, holds.
    /// False when `owner` holds no frame.
    pub(crate) fn enter_owned(&mut self, owner: u64) -> Result<bool> {
        let described = self.call("DOM.describeNode", json!({"backendNodeId": owner}))?;
        let Some(id) = described.pointer("/node/frameId").and_then(Value::as_str) else {
            return Ok(false);
        };
        let here = self.place.clone();
        let place = if described.pointer("/node/contentDocument").is_some() {
            Place {
                id: id.to_owned(),
                inner: true,
                ..here
            }
        } else {
            self.attach(&here, id, owner)?
        };
        self.go(place);
        Ok(true)
    }

    /// Moves to the frame whose current document `tag` names. False when no frame has it, as
    /// after that frame navigated.
    pub(crate) fn reach(&mut self, tag: Tag) -> Result<bool> {
        if self.tag()? == tag {
            return Ok(true);
        }
        if let Tag::Main(_) = tag {
            let main = self.tab.clone();
            self.go(main);
            return Ok(self.tag()? == tag);
        }
        self.seek(|frame| {
            let loader = text(frame, "loaderId");
            frame.get("parentId").is_some()
                && loader.is_some_and(|loader| Tag::of(loader, false) == tag)
        })
    }

    /// Moves to the first frame in the tab whose `Page.getFrameTree` entry `wanted` accepts,
    /// looking through each process's frames before the processes their iframes run in.
    /// False when none does.
    fn seek(&mut self, wanted: impl Fn(&Value) -> bool) -> Result<bool> {
        let remote = self.remote_frames()?;
        let mut roots = VecDeque::from([self.tab.clone()]);
        let mut found = None;
        while found.is_none()
            && let Some(root) = roots.pop_front()
        {
            let (place, children) = self.search(&root, &wanted, &remote)?;
            found = place;
            roots.extend(children);
        }
        Ok(found.map(|place| self.go(place)).is_some())
    }

    /// The frame `wanted` accepts in the process `root` is the root frame of; else the root
    /// frames of the processes its iframes run in, from `remote`.
    fn search(
        &mut self,
        root: &Place,
        wanted: impl Fn(&Value) -> bool,
        remote: &[(String, String)],
    ) -> Result<(Option<Place>, Vec<Place>)> {
        let tree = self
            .connection
            .call("Page.getFrameTree", json!({}), Some(&root.session))?;
        let mut frames = Vec::new();
        flatten(tree.get("frameTree"), &mut frames);
        let found = frames.iter().find(|frame| wanted(frame));
        if let Some(id) = found.and_then(|frame| text(frame, "id")) {
            let place = Place {
                id: id.to_owned(),
                inner: id != root.id,
                ..root.clone()
            };
            return Ok((Some(place), Vec::new()));
        }
        let ids: Vec<&str> = frames
            .iter()
            .filter_map(|frame| text(frame, "id"))
            .collect();
        let children = remote
            .iter()
            .filter(|(_, parent)| ids.contains(&parent.as_str()))
            .filter_map(|(child, _)| self.attach_child(root, child).ok())
            .collect();
        Ok((None, children))
    }

    /// Every frame in the browser that runs in a process of its own, by id, with the id of
    /// the frame its `<iframe>` is in.
    fn remote_frames(&mut self) -> Result<Vec<(String, String)>> {
        let targets = self.connection.call("Target.getTargets", json!({}), None)?;
        let infos = targets.get("targetInfos").and_then(Value::as_array);
        Ok(infos
            .into_iter()
            .flatten()
            .filter(|target| text(target, "type") == Some("iframe"))
            .filter_map(|target| {
                let id = text(target, "targetId")?.to_owned();
                Some((id, text(target, "parentFrameId")?.to_owned()))
            })
            .collect())
    }

    /// The frame `id`, which runs in a process of its own, from the process of `parent`.
    fn attach_child(&mut self, parent: &Place, id: &str) -> Result<Place> {
        let owner = self.connection.call(
            "DOM.getFrameOwner",
            json!({"frameId": id}),
            Some(&parent.session),
        )?;
        let owner = owner
            .get("backendNodeId")
            .and_then(Value::as_u64)
            .ok_or_else(|| Failure::new(Code::Protocol, "DOM.getFrameOwner returned no node"))?;
        self.attach(parent, id, owner)
    }

    /// The frame `id`, which runs in a process of its own and is held by the `<iframe>`
    /// `owner` in `parent`'s process, through a session on it.
    fn attach(&mut self, parent: &Place, id: &str, owner: u64) -> Result<Place> {
        let session = self.connection.attach(id)?;
        let mut hops = parent.hops.clone();
        hops.push(Hop {
            session: parent.session.clone(),
            owner,
        });
        Ok(Place {
            session,
            target: id.to_owned(),
            id: id.to_owned(),
            inner: false,
            hops,
        })
    }

    /// `point`, given in the viewport of the root frame of the frame's process, in the tab's
    /// viewport.
    pub(crate) fn in_tab(&mut self, point: Point) -> Result<Point> {
        let hops = self.place.hops.clone();
        hops.iter()
            .rev()
            .try_fold(point, |point, hop| self.through(hop, point))
    }

    /// `point`, given in the viewport of the frame `hop`'s `<iframe>` holds, in the viewport
    /// of the process the `<iframe>` is in.
    pub(crate) fn through(&mut self, hop: &Hop, point: Point) -> Result<Point> {
        let model = self.connection.call(
            "DOM.getBoxModel",
            json!({"backendNodeId": hop.owner}),
            Some(&hop.session),
        )?;
        let corner = |index: usize| {
            model
                .pointer(&format!("/model/content/{index}"))
                .and_then(Value::as_f64)
        };
        let (Some(left), Some(top)) = (corner(0), corner(1)) else {
            return Err(Failure::new(
                Code::Hidden,
                "the frame's <iframe> has no box on the page",
            ));
        };
        Ok(Point {
            x: point.x + left,
            y: point.y + top,
        })
    }
}

/// Every frame in a `Page.getFrameTree` node and below it, parents first.
pub(super) fn flatten<'t>(node: Option<&'t Value>, frames: &mut Vec<&'t Value>) {
    let Some(node) = node else {
        return;
    };
    frames.extend(node.get("frame"));
    let children = node.get("childFrames").and_then(Value::as_array);
    for child in children.into_iter().flatten() {
        flatten(Some(child), frames);
    }
}

fn text<'v>(value: &'v Value, name: &str) -> Option<&'v str> {
    value.get(name)?.as_str()
}
