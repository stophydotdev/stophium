//! What an action did, read once the page settles from it: the tab went to another page, a
//! tab opened, the page changed, or nothing visible changed. A watch in the isolated world of
//! the document acted on, unseen by the page, notes changes to its DOM, its fields and its
//! scrolling, there and in the shadow roots on the way to the element and the open ones below.
//! The tab's network and page events tell when the requests the action started are done, and
//! when the tab starts loading another document.

mod heard;
mod seen;
mod settling;
#[cfg(test)]
mod tests;
mod top;
mod typing;

use std::collections::HashSet;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::hand::Watched;
use crate::cdp::{Event, text};
use crate::challenge::{self, Wait};
use crate::failure::{Code, Result};
use crate::frame::Frame;
use crate::page;
use crate::tab::{self, Attached, Tab};
use crate::target::Element;
use heard::{Heard, Leaving};
pub(super) use seen::{Effect, Seen};
use seen::{main, signature, title};
use settling::Settling;

/// The animation frames a page holds still for to be settled: the first runs what the action
/// asked of the next frame, as a `requestAnimationFrame` callback, and the second what that
/// frame's rendering set off, as an `IntersectionObserver` callback. A task turn after them
/// runs the zero-delay timers set before it, which Chromium can let a due frame overtake. A
/// page that changed nothing by then and started no request shows no change from the action,
/// though a timer it set may change it later.
const FRAMES: u32 = 2;
/// How long typing into a field that answers typing, as [`typing::answers`] tells, waits for
/// the page to start answering, as a debounced autocomplete does a few hundred milliseconds
/// after the last key.
const GRACE: Duration = Duration::from_millis(500);
/// DOM changes this soon after typing are the page taking the keys, as a framework writes a
/// field's value back, not its answer to them.
const MARGIN: Duration = Duration::from_millis(50);
/// The longest one wait in the isolated world lasts, so the events Chromium sends meanwhile
/// are read before they pile up.
const SPELL: Duration = Duration::from_millis(250);
/// The longest a page that keeps changing is waited for.
const CHURN: Duration = Duration::from_millis(1_500);
/// The longest the requests the action started, or the start of a document it asked for, are
/// waited for.
const REQUESTS: Duration = Duration::from_secs(5);
/// The longest a document the action started to load is waited for.
const LOAD: Duration = Duration::from_secs(15);
/// The longest a tab the action opened has to show its address.
const OPENING: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(100);

/// Watches the document `this` is in for changes, typing and scrolling, until the next watch
/// in the same isolated world replaces it.
const WATCH: &str = include_str!("effect/watch.js");
const STOP: &str = "globalThis.stophiumWatch?.stop()";

/// The tab as it was before an action, and the watch on the document the action is on.
pub(super) struct Watch {
    tab: Attached,
    loader: String,
    url: String,
    tabs: HashSet<String>,
    /// The accessibility tree's signature before a hover, which can show what CSS reveals
    /// under the pointer with no DOM change.
    looks: Option<u64>,
    typed: bool,
    /// How long the page has to start answering typing.
    react: Duration,
    /// Whether the action is in a frame inside the tab, so the top document is watched too.
    top: bool,
}

impl Watch {
    /// Starts watching what an action does, as `watched` asks: on `element`'s document, or the
    /// frame's for `None`.
    pub(super) fn start(
        frame: &mut Frame,
        element: Option<&Element>,
        within: Option<&str>,
        watched: Watched,
    ) -> Result<Self> {
        let top = frame.top();
        let tab = Attached {
            session: top.session.clone(),
            id: top.id.clone(),
        };
        let (loader, url) = main(frame, &tab)?;
        let open = tab::list(&mut frame.connection, within)?;
        page::watch_responses(&mut frame.connection, &tab)?;
        page::forget_loads(&mut frame.connection, (&tab.session, &tab.id));
        let stale = |event: &Event| {
            event.method.starts_with("Network.") || heard::read(event, &tab.session)
        };
        while frame.connection.wait_for(stale, Duration::ZERO, "").is_ok() {}
        let around = top::watch(frame)?;
        match element {
            Some(element) => frame.call_on(element.node, WATCH, &[])?,
            None => frame.evaluate(&format!("({WATCH}).call(document)"))?,
        };
        let looks = (watched == Watched::Hovering)
            .then(|| signature(frame))
            .transpose()?;
        let typed = watched == Watched::Typing;
        let answers = typed && typing::answers(frame, element)?;
        Ok(Self {
            tab,
            loader,
            url,
            tabs: open.into_iter().map(|each| each.id).collect(),
            looks,
            typed,
            react: if answers { GRACE } else { Duration::ZERO },
            top: around,
        })
    }

    /// Waits for the page to settle from the action and says what it did: until the requests
    /// it started are done and the DOM has held still for [`FRAMES`] animation frames, or for
    /// the document it asked for to load. A page the action loaded that shows a bot challenge
    /// fails as `open` does. Chromium holds every call to a page whose next document has not
    /// come, so a page leaving for another is not read.
    pub(super) fn settle(self, frame: &mut Frame, within: Option<&str>) -> Result<Effect> {
        let mut settling = Settling::begin(&self, frame)?;
        while settling.step(&self, frame)? {}
        let mut settled = settling.settled();
        let left = REQUESTS.saturating_sub(settling.since());
        let heard = &mut settling.heard;
        if heard.leaving == Leaving::Asked {
            heard.until(frame, left, Heard::started)?;
        }
        let loading = heard.leaving == Leaving::Started;
        if loading {
            settled = self.load(frame, heard.document.take())?;
        }
        if !frame.connection.metering() && !frame.connection.keeps("Network.enable") {
            let off = json!({});
            frame
                .connection
                .send("Network.disable", off, Some(&self.tab.session))?;
        }
        if loading && !settled {
            let seen = Seen::Loading;
            return Ok(Effect { seen, settled });
        }
        frame.evaluate(STOP).ok();
        let seen = self.judge(frame, within, settling)?;
        if let Seen::Opened(opened) = &seen {
            settled &= arrived(frame, opened)?;
        }
        Ok(Effect { seen, settled })
    }

    /// What the action did, from how the tab is now, or else what the watch saw `inside` it.
    fn judge(&self, frame: &mut Frame, within: Option<&str>, settling: Settling) -> Result<Seen> {
        let (loader, url) = main(frame, &self.tab)?;
        let looked = self.looks.map(|_| signature(frame)).transpose()?;
        let inside = match settling.read {
            Some(read) if settling.heard.leaving == Leaving::No => read.seen,
            _ => Seen::Changed(String::new()),
        };
        let around = self.top.then(|| top::seen_there(frame)).transpose()?;
        let inside = match around {
            Some(Seen::Changed(shown)) if !matches!(inside, Seen::Changed(_)) => {
                Seen::Changed(shown)
            }
            _ => inside,
        };
        Ok(
            if let Some(opened) = self.opened(frame, within, settling.heard.opening)? {
                Seen::Opened(opened)
            } else if loader != self.loader || url != self.url {
                Seen::Navigated(url, title(frame, &self.tab)?)
            } else if inside == Seen::Unchanged && looked != self.looks {
                Seen::Changed(String::new())
            } else {
                inside
            },
        )
    }

    /// Waits for the document the tab started to load, then for a bot challenge on it to
    /// clear by itself, as `open` does; says whether it loaded in time.
    fn load(&self, frame: &mut Frame, mut document: Option<Value>) -> Result<bool> {
        let tab = &self.tab;
        let stopped = |event: &Event| {
            page::is_document(event, tab)
                || (event.method == "Page.frameStoppedLoading"
                    && event.session.as_deref() == Some(tab.session.as_str())
                    && text(&event.params, "/frameId") == Some(&tab.id))
        };
        let deadline = Instant::now() + LOAD;
        let mut loaded = None;
        while loaded.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            match frame.connection.wait_for(stopped, left, "the next page") {
                Ok(event) if page::is_document(&event, tab) => document = response(&event),
                Ok(_) => loaded = Some(true),
                Err(failure) if failure.code == Code::Timeout => loaded = Some(false),
                Err(failure) => return Err(failure),
            }
        }
        let loaded = loaded == Some(true);
        if loaded {
            challenge::landed(&mut frame.connection, tab, document, Wait::default().wait)?;
        }
        Ok(loaded)
    }

    /// The tab the action opened, once it shows an address or a title of its own, as a popup
    /// the page writes into does, or [`OPENING`] passed. When the page asked for a window,
    /// `opening`, its tab is waited for too.
    fn opened(
        &self,
        frame: &mut Frame,
        within: Option<&str>,
        opening: bool,
    ) -> Result<Option<Tab>> {
        let deadline = Instant::now() + OPENING;
        let blank = ["", "about:blank"];
        let shown =
            |new: &Tab| !blank.contains(&new.url.as_str()) || !blank.contains(&new.title.as_str());
        let mut new = self.new_tab(frame, within)?;
        while new.as_ref().map_or(opening, |new| !shown(new)) && Instant::now() < deadline {
            thread::sleep(POLL);
            new = self.new_tab(frame, within)?;
        }
        Ok(new)
    }

    fn new_tab(&self, frame: &mut Frame, within: Option<&str>) -> Result<Option<Tab>> {
        let open = tab::list(&mut frame.connection, within)?;
        Ok(open.into_iter().find(|each| !self.tabs.contains(&each.id)))
    }
}

/// Waits up to [`LOAD`] for the tab an action opened to load its document, as `open` waits
/// for a page; says whether it did. Chromium repeats the lifecycle states a document already
/// reached once they are turned on, and holds a call to a tab until its next document came, so
/// the frame tree names the document whose load counts.
fn arrived(frame: &mut Frame, opened: &Tab) -> Result<bool> {
    let tab = tab::attach(&mut frame.connection, opened)?;
    tab::watch_lifecycle(&mut frame.connection, &tab)?;
    let (document, _) = main(frame, &tab)?;
    let load = page::lifecycle(&tab, "load", &document);
    match frame.connection.wait_for(load, LOAD, "the tab it opened") {
        Ok(_) => Ok(true),
        Err(failure) if failure.code == Code::Timeout => Ok(false),
        Err(failure) => Err(failure),
    }
}

fn response(event: &Event) -> Option<Value> {
    event.params.get("response").cloned()
}
