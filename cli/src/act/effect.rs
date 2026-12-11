//! What an action did, read once the page settles from it: the tab went to another page, a
//! tab opened, the page changed, or nothing visible changed. A watch in the isolated world of
//! the document acted on, unseen by the page, notes changes to its DOM, its fields and its
//! scrolling, there and in the shadow roots on the way to the element and the open ones below.
//! The tab's network and page events tell when the requests the action started are done, and
//! when the tab starts loading another document.

mod seen;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cdp::{Event, text};
use crate::challenge::{self, Wait};
use crate::failure::{Code, Result};
use crate::frame::Frame;
use crate::page;
use crate::tab::{self, Attached, Tab};
use crate::target::Element;
pub(super) use seen::{Effect, Seen};
use seen::{Read, main, read, signature, title};

/// How long the page has to start reacting once the action is done; one that has not by then
/// ignored it.
const REACT: Duration = Duration::from_millis(500);
/// A page that changed is settled once it has held still this long.
const QUIET: Duration = Duration::from_millis(100);
/// DOM changes this soon after typing are the page taking the keys, as a framework writes a
/// field's value back, not its answer to them.
const MARGIN: Duration = Duration::from_millis(50);
/// The longest a page that keeps changing is waited for.
const CHURN: Duration = Duration::from_millis(1_500);
/// The longest the requests the action started are waited for.
const REQUESTS: Duration = Duration::from_secs(5);
/// The longest a document the action started to load is waited for.
const LOAD: Duration = Duration::from_secs(15);
/// The longest a tab the action opened has to show its address.
const OPENING: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(25);
/// The requests whose end the page is waited for; images, fonts and media load in their time.
const AWAITED: [&str; 4] = ["Document", "XHR", "Fetch", "Script"];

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
}

impl Watch {
    /// Starts watching what an action does: on `element`'s document, or the frame's for
    /// `None`. `hover` compares the accessibility tree too.
    pub(super) fn start(
        frame: &mut Frame,
        element: Option<&Element>,
        within: Option<&str>,
        hover: bool,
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
        let stale = |event: &Event| event.method.starts_with("Network.");
        while frame.connection.wait_for(stale, Duration::ZERO, "").is_ok() {}
        match element {
            Some(element) => frame.call_on(element.node, WATCH, &[])?,
            None => frame.evaluate(&format!("({WATCH}).call(document)"))?,
        };
        let looks = hover.then(|| signature(frame)).transpose()?;
        Ok(Self {
            tab,
            loader,
            url,
            tabs: open.into_iter().map(|each| each.id).collect(),
            looks,
        })
    }

    /// Waits for the page to settle from the action and says what it did. `typed` for typing,
    /// whose own changes say nothing about how the page took them. A page the action loaded
    /// that shows a bot challenge fails as `open` does. Chromium holds every call to a page
    /// whose next document has not come, so a page still loading is not read.
    pub(super) fn settle(
        self,
        frame: &mut Frame,
        within: Option<&str>,
        typed: bool,
    ) -> Result<Effect> {
        let done = Instant::now();
        let (mut heard, mut settled, mut over) = (Heard::default(), false, false);
        while !over {
            heard.listen(frame, &self.tab, POLL)?;
            let after = done.elapsed();
            settled = heard.requests.is_empty() && quiet(&read(frame), after, typed);
            over = settled || heard.loading || after >= heard.limit();
        }
        if heard.loading {
            settled = self.load(frame, heard.document)?;
        }
        if !frame.connection.metering() && !frame.connection.keeps("Network.enable") {
            let off = json!({});
            frame
                .connection
                .send("Network.disable", off, Some(&self.tab.session))?;
        }
        if heard.loading && !settled {
            let seen = Seen::Loading;
            return Ok(Effect { seen, settled });
        }
        let inside = inside(&read(frame), typed);
        frame.evaluate(STOP).ok();
        let seen = self.judge(frame, within, inside)?;
        Ok(Effect { seen, settled })
    }

    /// What the action did, from how the tab is now, or else what the watch saw `inside` it.
    fn judge(&self, frame: &mut Frame, within: Option<&str>, inside: Seen) -> Result<Seen> {
        let (loader, url) = main(frame, &self.tab)?;
        let looked = self.looks.map(|_| signature(frame)).transpose()?;
        Ok(if let Some(opened) = self.opened(frame, within)? {
            Seen::Opened(opened)
        } else if loader != self.loader || url != self.url {
            Seen::Navigated(url, title(frame, &self.tab)?)
        } else if inside == Seen::Unchanged && looked != self.looks {
            Seen::Changed(String::new())
        } else {
            inside
        })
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
    /// the page writes into does, or [`OPENING`] passed.
    fn opened(&self, frame: &mut Frame, within: Option<&str>) -> Result<Option<Tab>> {
        let deadline = Instant::now() + OPENING;
        let blank = ["", "about:blank"];
        let shown =
            |new: &Tab| !blank.contains(&new.url.as_str()) || !blank.contains(&new.title.as_str());
        let mut new = self.new_tab(frame, within)?;
        while new.as_ref().is_some_and(|new| !shown(new)) && Instant::now() < deadline {
            thread::sleep(POLL * 4);
            new = self.new_tab(frame, within)?;
        }
        Ok(new)
    }

    fn new_tab(&self, frame: &mut Frame, within: Option<&str>) -> Result<Option<Tab>> {
        let open = tab::list(&mut frame.connection, within)?;
        Ok(open.into_iter().find(|each| !self.tabs.contains(&each.id)))
    }
}

/// Whether the page has settled, by what the watch saw `after` the action ended: once the DOM
/// has held still after a change, or the page has had [`REACT`] to start changing. Typing waits
/// for a change that comes after it, as suggestions do.
fn quiet(seen: &Read, after: Duration, typed: bool) -> bool {
    match seen.mutated.filter(|_| typed) {
        Some(since) if since + MARGIN < after => since >= QUIET,
        _ if typed || !seen.active() => after >= REACT,
        _ => seen.since >= QUIET && after >= QUIET,
    }
}

/// What the action did inside the document, by what the watch saw.
fn inside(seen: &Read, typed: bool) -> Seen {
    if seen.mutated.is_some() || (seen.typed && !typed) {
        Seen::Changed(seen.shown.clone())
    } else if seen.scrolled {
        Seen::Scrolled
    } else if typed {
        Seen::Typed
    } else {
        Seen::Unchanged
    }
}

fn response(event: &Event) -> Option<Value> {
    event.params.get("response").cloned()
}

/// What Chromium said about the tab since the action: the requests it started that are not
/// done, the response of a new document, and whether the tab started loading one.
#[derive(Default)]
struct Heard {
    requests: HashSet<String>,
    document: Option<Value>,
    loading: bool,
}

impl Heard {
    /// Takes what Chromium sends about the tab within `wait`, or until it starts loading.
    fn listen(&mut self, frame: &mut Frame, tab: &Attached, wait: Duration) -> Result<()> {
        let ours = |event: &Event| {
            event.session.as_deref() == Some(tab.session.as_str())
                && (event.method.starts_with("Network.")
                    || event.method == "Page.frameStartedLoading")
        };
        let deadline = Instant::now() + wait;
        while !self.loading {
            let left = deadline.saturating_duration_since(Instant::now());
            match frame.connection.wait_for(ours, left, "the page") {
                Ok(event) => self.take(&event, tab),
                Err(failure) if failure.code == Code::Timeout => return Ok(()),
                Err(failure) => return Err(failure),
            }
        }
        Ok(())
    }

    fn take(&mut self, event: &Event, tab: &Attached) {
        let params = &event.params;
        let id = text(params, "/requestId").unwrap_or_default().to_owned();
        let kind = text(params, "/type").unwrap_or_default();
        match event.method.as_str() {
            "Page.frameStartedLoading" => {
                self.loading |= text(params, "/frameId") == Some(&tab.id);
            }
            "Network.requestWillBeSent" if AWAITED.contains(&kind) => self.requests.extend([id]),
            "Network.loadingFinished" | "Network.loadingFailed" => {
                self.requests.retain(|request| *request != id);
            }
            "Network.responseReceived" if page::is_document(event, tab) => {
                self.document = response(event);
            }
            _ => {}
        }
    }

    /// The longest the page is waited for: longer while requests the action started run.
    fn limit(&self) -> Duration {
        if self.requests.is_empty() {
            CHURN
        } else {
            REQUESTS
        }
    }
}
