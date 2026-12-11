//! What Chromium says about the tab while an action settles: the requests it started, a
//! document it asked for or started to load, and a window it opened.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::cdp::{Event, text};
use crate::failure::{Code, Result};
use crate::frame::Frame;
use crate::page;
use crate::tab::Attached;

/// The requests whose end the page is waited for; images, fonts and media load in their time.
const AWAITED: [&str; 4] = ["Document", "XHR", "Fetch", "Script"];
/// The page events settling reads.
const HEARD: [&str; 3] = [
    "Page.frameStartedLoading",
    "Page.frameRequestedNavigation",
    "Page.windowOpen",
];

/// Whether the tab is going to another document.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Leaving {
    No,
    /// The page asked for one, as a form's submission does a moment before it starts.
    Asked,
    /// It started loading one.
    Started,
}

/// What Chromium said about the tab since the action: the requests it started that are not
/// done, whether it is going to another document and that document's response, and whether
/// the page asked for a window.
pub(super) struct Heard {
    tab: Attached,
    pub(super) requests: HashSet<String>,
    pub(super) leaving: Leaving,
    pub(super) document: Option<Value>,
    pub(super) opening: bool,
}

impl Heard {
    /// Listens to the tab `tab`, having heard nothing yet.
    pub(super) fn new(tab: Attached) -> Self {
        Self {
            tab,
            requests: HashSet::new(),
            leaving: Leaving::No,
            document: None,
            opening: false,
        }
    }

    /// Takes what Chromium sends about the tab until `done` says it heard enough, or `wait`
    /// passes. With no wait, takes what came so far.
    pub(super) fn until(
        &mut self,
        frame: &mut Frame,
        wait: Duration,
        done: fn(&Self) -> bool,
    ) -> Result<()> {
        let deadline = Instant::now() + wait;
        while !done(self) && self.hear(frame, deadline)? {}
        Ok(())
    }

    /// Whether the tab started loading another document.
    pub(super) fn started(&self) -> bool {
        self.leaving == Leaving::Started
    }

    /// Whether the requests the action started are done, or the tab is going elsewhere.
    pub(super) fn finished(&self) -> bool {
        self.requests.is_empty() || self.leaving != Leaving::No
    }

    /// Takes the next event about the tab that settling reads, before `deadline`; says whether
    /// one came. The tab's other events, such as the end of a load, stay queued for what waits
    /// for them.
    fn hear(&mut self, frame: &mut Frame, deadline: Instant) -> Result<bool> {
        let session = self.tab.session.clone();
        let left = deadline.saturating_duration_since(Instant::now());
        match frame
            .connection
            .wait_for(|event| read(event, &session), left, "the page")
        {
            Ok(event) => self.take(&event),
            Err(failure) if failure.code == Code::Timeout => return Ok(false),
            Err(failure) => return Err(failure),
        }
        Ok(true)
    }

    fn take(&mut self, event: &Event) {
        let params = &event.params;
        let main = text(params, "/frameId") == Some(&self.tab.id);
        let id = text(params, "/requestId").unwrap_or_default().to_owned();
        let kind = text(params, "/type").unwrap_or_default();
        let here = text(params, "/disposition") == Some("currentTab");
        match event.method.as_str() {
            "Page.frameStartedLoading" if main => self.leaving = Leaving::Started,
            "Page.frameRequestedNavigation" if main && here => {
                self.leaving = self.leaving.max(Leaving::Asked);
            }
            "Page.windowOpen" => self.opening = true,
            "Network.requestWillBeSent" if AWAITED.contains(&kind) => self.requests.extend([id]),
            "Network.loadingFinished" | "Network.loadingFailed" => {
                self.requests.retain(|request| *request != id);
            }
            "Network.responseReceived" if page::is_document(event, &self.tab) => {
                self.document = params.get("response").cloned();
            }
            _ => {}
        }
    }
}

/// Whether settling reads `event`, as one about the tab whose session is `session`.
pub(super) fn read(event: &Event, session: &str) -> bool {
    event.session.as_deref() == Some(session)
        && (event.method.starts_with("Network.") || HEARD.contains(&event.method.as_str()))
}
