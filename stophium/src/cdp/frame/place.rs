use std::collections::VecDeque;

use serde_json::{Value, json};

use super::Frame;
use crate::cdp::input::Point;
use crate::cdp::reference::Tag;
use crate::cdp::text;
use crate::failure::{Code, Failure, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) session: String,
    /// The target `session` is attached to: the tab, or the frame at the root of a process
    /// of its own. It stays the same from one command to the next, as sessions do not.
    pub(crate) target: String,
    pub(crate) id: String,
    pub(crate) inner: bool,
    pub(crate) hops: Vec<Hop>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hop {
    pub(crate) session: String,
    pub(crate) owner: u64,
}

impl Frame {
    pub(crate) fn enter(&mut self, id: &str) -> Result<()> {
        let found = seek(self, |frame| text(frame, "/id") == Some(id))?;
        found.then_some(()).ok_or_else(gone)
    }

    pub(crate) fn enter_owned(&mut self, owner: u64) -> Result<bool> {
        let described = self.call("DOM.describeNode", json!({"backendNodeId": owner}))?;
        let Some(id) = text(&described, "/node/frameId") else {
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

    pub(crate) fn reach(&mut self, tag: Tag) -> Result<bool> {
        if self.tag()? == tag {
            return Ok(true);
        }
        if let Tag::Main(_) = tag {
            self.go(self.tab.clone());
            return Ok(self.tag()? == tag);
        }
        seek(self, |frame| {
            let loader = text(frame, "/loaderId");
            frame.get("parentId").is_some()
                && loader.is_some_and(|loader| Tag::of(loader, false) == tag)
        })
    }

    fn attach(&mut self, parent: &Place, id: &str, owner: u64) -> Result<Place> {
        let session = self.connection.attach(id)?;
        let hop = Hop {
            session: parent.session.clone(),
            owner,
        };
        Ok(Place {
            session,
            target: id.to_owned(),
            id: id.to_owned(),
            inner: false,
            hops: [parent.hops.as_slice(), &[hop]].concat(),
        })
    }

    pub(crate) fn in_tab(&mut self, point: Point) -> Result<Point> {
        let hops = self.place.hops.clone();
        let mut hops = hops.iter().rev();
        hops.try_fold(point, |point, hop| self.through(hop, point))
    }

    pub(crate) fn through(&mut self, hop: &Hop, point: Point) -> Result<Point> {
        let model = self.connection.call(
            "DOM.getBoxModel",
            json!({"backendNodeId": hop.owner}),
            Some(&hop.session),
        )?;
        let corner = |index: usize| model.pointer(&format!("/model/content/{index}"))?.as_f64();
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

fn seek(frame: &mut Frame, wanted: impl Fn(&Value) -> bool) -> Result<bool> {
    let targets = frame
        .connection
        .call("Target.getTargets", json!({}), None)?;
    let targets = targets.get("targetInfos").and_then(Value::as_array);
    let remote: Vec<(&str, &str)> = targets
        .into_iter()
        .flatten()
        .filter(|target| text(target, "/type") == Some("iframe"))
        .filter_map(|target| Some((text(target, "/targetId")?, text(target, "/parentFrameId")?)))
        .collect();
    let mut roots = VecDeque::from([frame.tab.clone()]);
    while let Some(root) = roots.pop_front() {
        let session = Some(root.session.as_str());
        let tree = frame
            .connection
            .call("Page.getFrameTree", json!({}), session)?;
        let entries = tree.get("frameTree").map_or_default(flatten);
        let found = entries.iter().find(|entry| wanted(entry));
        if let Some(id) = found.and_then(|entry| text(entry, "/id")) {
            let inner = id != root.id;
            frame.go(Place {
                id: id.to_owned(),
                inner,
                ..root
            });
            return Ok(true);
        }
        let ids: Vec<_> = entries
            .iter()
            .filter_map(|entry| text(entry, "/id"))
            .collect();
        for (child, _) in remote.iter().filter(|(_, parent)| ids.contains(parent)) {
            roots.extend(hop(frame, &root, child));
        }
    }
    Ok(false)
}

fn hop(frame: &mut Frame, parent: &Place, child: &str) -> Option<Place> {
    let session = Some(parent.session.as_str());
    let owner = frame
        .connection
        .call("DOM.getFrameOwner", json!({"frameId": child}), session);
    let owner = owner.ok()?.get("backendNodeId")?.as_u64()?;
    frame.attach(parent, child, owner).ok()
}

pub(super) fn gone() -> Failure {
    Failure::new(
        Code::NotFound,
        "the chosen frame is no longer on the page; `stophium frame main` goes back to the page",
    )
}

pub(super) fn flatten(node: &Value) -> Vec<&Value> {
    let children = node.get("childFrames").and_then(Value::as_array);
    let children = children.into_iter().flatten().flat_map(flatten);
    node.get("frame").into_iter().chain(children).collect()
}
