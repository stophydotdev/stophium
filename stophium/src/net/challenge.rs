//! Bot challenges: telling a vendor's challenge page from the page a site meant to send, and
//! waiting a while for one to clear by itself. stophium detects challenges and never solves
//! them.
//!
//! `markers.json` lists the signs that give each vendor's challenge away, as the vendor's docs
//! or a public writeup describe them; the pull request that adds an entry cites its source. The
//! first entry a page shows names its challenge, so the most telling ones come first. A `block`
//! is a vendor's refusal without a challenge page the table knows.

#[cfg(test)]
mod tests;

use std::iter;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::browser::page;
use crate::browser::tab::Attached;
use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};

/// How often a challenge is checked again while it may clear.
const POLL: Duration = Duration::from_millis(250);

/// Reads the markers in an isolated world, which the page's scripts cannot see.
/// `document.cookie` throws in a `data:` page.
const READ: &str = include_str!("challenge/read.js");

/// One vendor's challenge: the signs that must all show when it is there, at most one of them
/// an element.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    vendor: String,
    kind: String,
    /// The statuses the document must have come with for the signs to count; any when empty.
    #[serde(default)]
    status: Vec<u64>,
    /// A header of the response the document came in, by lower-case name, whose lower-case
    /// value holds this text.
    header: Option<(String, String)>,
    /// A cookie the page can read whose name starts with this text.
    cookie: Option<String>,
    /// An element in the document that matches this CSS selector.
    element: Option<String>,
    /// The document's whole title.
    title: Option<String>,
}

/// Every marker, the most telling first.
fn markers() -> Vec<Marker> {
    serde_json::from_str(include_str!("challenge/markers.json")).unwrap_or_default()
}

/// What a page shows that can give a challenge away: read from the document, or from the
/// response it came in.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Page {
    /// The headers of the response the document came in, when the command saw it come.
    headers: Value,
    /// The status the document came with, or 0 when unknown.
    status: u64,
    title: String,
    /// The cookies the page can read, as `document.cookie` lists them.
    cookies: String,
    /// Whether each marker's selector matches, in table order; empty before the document is
    /// read.
    matched: Vec<bool>,
    url: String,
    /// Whether the document finished loading.
    ready: bool,
}

impl Page {
    /// The first marker the page shows.
    fn marker(&self) -> Option<Marker> {
        let read = self.matched.iter().map(|found| Some(*found));
        let mut found = markers().into_iter().zip(read.chain(iter::repeat(None)));
        let (marker, _) = found.find(|(marker, matched)| marker.shows(self, *matched))?;
        Some(marker)
    }

    fn header(&self, name: &str) -> Option<String> {
        let mut headers = self.headers.as_object()?.iter();
        let (_, value) = headers.find(|(key, _)| key.eq_ignore_ascii_case(name))?;
        Some(value.as_str()?.to_ascii_lowercase())
    }
}

impl Marker {
    /// Whether the page shows every sign. `matched` says whether the marker's selector
    /// matches; it is `None` before the document is read, when element and cookie signs may
    /// yet show.
    fn shows(&self, page: &Page, matched: Option<bool>) -> bool {
        let status = self.status.is_empty() || self.status.contains(&page.status);
        let header = |(name, text): &(String, String)| {
            page.header(name)
                .is_some_and(|value| value.contains(text.as_str()))
        };
        let mut cookies = page.cookies.split(';').map(str::trim_start);
        let cookie = |prefix: &String| {
            matched.is_none() || cookies.any(|cookie| cookie.starts_with(prefix.as_str()))
        };
        let title = |title: &String| page.title.trim() == title;
        status
            && self.header.as_ref().is_none_or(header)
            && self.title.as_ref().is_none_or(title)
            && self.cookie.as_ref().is_none_or(cookie)
            && (self.element.is_none() || matched.unwrap_or(true))
    }
}

/// A bot challenge a page showed: the vendor and the kind of page, whether it cleared by itself,
/// and how long the wait for that took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    /// Who serves it, such as `cloudflare` or `datadome`.
    pub vendor: String,
    /// What it is, such as `interstitial` or `block`.
    pub kind: String,
    /// Whether it went away by itself while the read waited.
    pub cleared: bool,
    /// How long the read waited for it.
    pub waited: Duration,
}

impl Challenge {
    fn new(marker: Marker, cleared: bool, waited: Duration) -> Self {
        let Marker { vendor, kind, .. } = marker;
        Self {
            vendor,
            kind,
            cleared,
            waited,
        }
    }
}

/// Checks the page the tab landed on, given the response its document came in, and waits up
/// to `wait` for a challenge to clear by itself. `None` for a page with no challenge, else the
/// challenge and the address it showed at. The document is read only when the response and the
/// title leave a marker possible: a renderer just done loading answers late.
pub(crate) fn landed(
    connection: &mut Connection,
    tab: &Attached,
    response: Option<Value>,
    wait: Duration,
) -> Result<Option<(Challenge, String)>> {
    if let Some(response) = &response {
        let info = connection.call("Target.getTargetInfo", json!({}), Some(&tab.session))?;
        let title = crate::cdp::text(&info, "/targetInfo/title").unwrap_or_default();
        if !may_show(title, response) {
            return Ok(None);
        }
    }
    landed_shown(connection, tab, response, wait)
}

/// [`landed`] once [`may_show`] said a marker may show, or no response came to judge by.
pub(crate) fn landed_shown(
    connection: &mut Connection,
    tab: &Attached,
    response: Option<Value>,
    wait: Duration,
) -> Result<Option<(Challenge, String)>> {
    let started = Instant::now();
    let mut headers = response.and_then(|response| response.get("headers").cloned());
    let first = match read(connection, tab, headers.as_ref()) {
        Err(failure) if failure.code == Code::Protocol => return Ok(None),
        first => first?,
    };
    let (Some(mut shown), mut url) = (first.marker(), first.url) else {
        return Ok(None);
    };
    page::watch_responses(connection, tab)?;
    loop {
        let left = wait.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Ok(Some((Challenge::new(shown, false, started.elapsed()), url)));
        }
        let next = |event: &_| page::is_document(event, tab);
        match connection.wait_for(next, POLL.min(left), "a new document") {
            Ok(event) => headers = event.params.pointer("/response/headers").cloned(),
            Err(failure) if failure.code == Code::Timeout => {}
            Err(failure) => return Err(failure),
        }
        match read(connection, tab, headers.as_ref()) {
            Err(failure) if failure.code == Code::Protocol => {}
            Err(failure) => return Err(failure),
            Ok(now) => match now.marker() {
                Some(marker) => (shown, url) = (marker, now.url),
                None if now.ready => {
                    let cleared = Challenge::new(shown, true, started.elapsed());
                    return Ok(Some((cleared, url)));
                }
                None => {}
            },
        }
    }
}

/// The challenge the tab shows now, read from the document alone, and the tab's address.
pub(crate) fn shown(
    connection: &mut Connection,
    tab: &Attached,
) -> Result<(Option<Challenge>, String)> {
    let page = read(connection, tab, None)?;
    let shown = page.marker();
    Ok((
        shown.map(|marker| Challenge::new(marker, false, Duration::ZERO)),
        page.url,
    ))
}

/// Whether some marker may show once the document is read, judged from the response it came
/// in and the tab's title alone.
pub(crate) fn may_show(title: &str, response: &Value) -> bool {
    let mut outside = Page::deserialize(response).unwrap_or_default();
    title.clone_into(&mut outside.title);
    outside.marker().is_some()
}

fn read(connection: &mut Connection, tab: &Attached, headers: Option<&Value>) -> Result<Page> {
    let session = Some(tab.session.as_str());
    let world = json!({"frameId": tab.id, "worldName": ""});
    let world = connection.call("Page.createIsolatedWorld", world, session)?;
    let selectors = markers().into_iter().map(|marker| marker.element);
    let call = json!({
        "functionDeclaration": READ,
        "executionContextId": world.get("executionContextId"),
        "arguments": [{"value": selectors.collect::<Vec<_>>()}],
        "returnByValue": true,
    });
    let reply = connection.call("Runtime.callFunctionOn", call, session)?;
    let page = reply.pointer("/result/value");
    let page = page.filter(|_| reply.get("exceptionDetails").is_none());
    let page = page.and_then(|page| Page::deserialize(page).ok());
    let unread = "the challenge check could not read the page";
    let mut page = page.ok_or_else(|| Failure::new(Code::Protocol, unread))?;
    page.headers = headers.cloned().unwrap_or_default();
    Ok(page)
}
