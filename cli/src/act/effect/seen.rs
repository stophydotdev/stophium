//! What an action did, and the page facts it is judged by: what the watch saw, the tab's
//! main document and address, and the accessibility tree's signature.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Duration;

use serde_json::{Value, json};

use super::QUIET;
use crate::cdp::text;
use crate::failure::Result;
use crate::frame::Frame;
use crate::snapshot;
use crate::tab::{Attached, Tab};

const READ: &str = "globalThis.stophiumWatch?.read() ?? null";

/// What the action did.
#[derive(Debug, PartialEq)]
pub(in crate::act) enum Seen {
    /// The tab went to another page: its address and title.
    Navigated(String, String),
    /// The action opened this tab, which commands use from now on.
    Opened(Tab),
    /// The tab started loading another page, which has not come yet.
    Loading,
    /// The page changed, showing this text new, if any.
    Changed(String),
    Scrolled,
    /// Typing that the page took without changing anything else.
    Typed,
    Unchanged,
}

/// What the action did, and whether the page was still changing or loading after the wait.
pub(in crate::act) struct Effect {
    pub(in crate::act) seen: Seen,
    pub(in crate::act) settled: bool,
}

/// What the watch saw: how long ago the DOM last changed, if it did; input in fields or new
/// values in them; scrolling; and how long ago the last of these was, or the watch started.
pub(super) struct Read {
    pub(super) mutated: Option<Duration>,
    pub(super) typed: bool,
    pub(super) scrolled: bool,
    pub(super) since: Duration,
    /// The visible text the DOM's changes added, a few hundred characters at most.
    pub(super) shown: String,
}

impl Read {
    pub(super) fn active(&self) -> bool {
        self.mutated.is_some() || self.typed || self.scrolled
    }
}

/// What the watch saw so far. A document that is gone, as when its frame loaded another,
/// counts as a DOM that changed [`QUIET`] ago.
pub(super) fn read(frame: &mut Frame) -> Read {
    let gone = Read {
        mutated: Some(QUIET),
        typed: false,
        scrolled: false,
        since: QUIET,
        shown: String::new(),
    };
    let Ok(read) = frame.evaluate(READ) else {
        return gone;
    };
    let ago = |name: &str| {
        let ms = read.get(name).and_then(Value::as_f64)?;
        Duration::try_from_secs_f64(ms.max(0.0) / 1_000.0).ok()
    };
    let flag = |name: &str| read.get(name).and_then(Value::as_bool);
    let (Some(since), Some(typed), Some(scrolled)) =
        (ago("since"), flag("typed"), flag("scrolled"))
    else {
        return gone;
    };
    let shown = read.get("shown").and_then(Value::as_str);
    Read {
        mutated: ago("mutated"),
        typed,
        scrolled,
        since,
        shown: shown.unwrap_or_default().to_owned(),
    }
}

/// The tab's main document and address, with its fragment.
pub(super) fn main(frame: &mut Frame, tab: &Attached) -> Result<(String, String)> {
    let session = Some(tab.session.as_str());
    let tree = frame
        .connection
        .call("Page.getFrameTree", json!({}), session)?;
    let field = |name: &str| {
        let value = text(&tree, &format!("/frameTree/frame/{name}"));
        value.unwrap_or_default().to_owned()
    };
    Ok((field("loaderId"), field("url") + &field("urlFragment")))
}

pub(super) fn title(frame: &mut Frame, tab: &Attached) -> Result<String> {
    let info = frame
        .connection
        .call("Target.getTargetInfo", json!({}), Some(&tab.session))?;
    Ok(text(&info, "/targetInfo/title")
        .unwrap_or_default()
        .to_owned())
}

/// The frame's document and what it says, by the role, name and state of each node.
pub(super) fn signature(frame: &mut Frame) -> Result<u64> {
    let mut hasher = DefaultHasher::new();
    for node in snapshot::full_tree(frame)?.nodes {
        (node.ignored, node.role(), node.raw_text()).hash(&mut hasher);
    }
    Ok(hasher.finish())
}

impl Effect {
    /// What the action did, in a few words.
    pub(in crate::act) fn said(&self) -> Option<String> {
        let still = match &self.seen {
            _ if self.settled => "",
            Seen::Navigated(..) | Seen::Opened(_) | Seen::Loading => ", still loading",
            Seen::Changed(_) | Seen::Scrolled | Seen::Typed | Seen::Unchanged => ", still changing",
        };
        let said = match &self.seen {
            Seen::Navigated(url, title) => format!("navigated to {title:?} {url}"),
            Seen::Opened(tab) => format!(
                "opened tab {} {:?} {}, which commands use from now on",
                tab.short_id(),
                tab.title,
                tab.url
            ),
            Seen::Loading => "started loading another page".to_owned(),
            Seen::Changed(shown) if shown.is_empty() => "the page changed".to_owned(),
            Seen::Changed(shown) => format!("the page changed: {:?}", clipped(shown)),
            Seen::Scrolled => "scrolled".to_owned(),
            Seen::Typed if self.settled => return None,
            Seen::Typed => "typed".to_owned(),
            Seen::Unchanged => "no visible change".to_owned(),
        };
        Some(format!("{said}{still}"))
    }

    pub(in crate::act) fn json(&self) -> Value {
        let (seen, url, tab) = match &self.seen {
            Seen::Navigated(url, _) => ("navigated", Some(url.as_str()), None),
            Seen::Opened(tab) => ("opened", Some(tab.url.as_str()), Some(tab.short_id())),
            Seen::Loading => ("loading", None, None),
            Seen::Changed(_) => ("changed", None, None),
            Seen::Scrolled => ("scrolled", None, None),
            Seen::Typed => ("typed", None, None),
            Seen::Unchanged => ("unchanged", None, None),
        };
        let mut json = json!({"page": seen, "url": url, "tab": tab, "settled": self.settled});
        if let (Some(fields), Seen::Changed(shown)) = (json.as_object_mut(), &self.seen) {
            fields.insert("shown".to_owned(), shown.as_str().into());
        }
        json
    }
}

/// How much of the text an action showed its line quotes.
const SHOWN: usize = 200;

fn clipped(text: &str) -> String {
    if text.chars().count() <= SHOWN {
        return text.to_owned();
    }
    text.chars().take(SHOWN).chain(['…']).collect()
}
