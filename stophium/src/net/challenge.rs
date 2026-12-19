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

const POLL: Duration = Duration::from_millis(250);

/// Reads the markers in an isolated world, which the page's scripts cannot see.
/// `document.cookie` throws in a `data:` page.
const READ: &str = include_str!("challenge/read.js");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    vendor: String,
    kind: String,
    #[serde(default)]
    status: Vec<u64>,
    header: Option<(String, String)>,
    cookie: Option<String>,
    element: Option<String>,
    title: Option<String>,
}

fn markers() -> Vec<Marker> {
    serde_json::from_str(include_str!("challenge/markers.json")).unwrap_or_default()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Page {
    headers: Value,
    status: u64,
    title: String,
    cookies: String,
    matched: Vec<bool>,
    url: String,
    ready: bool,
}

impl Page {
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

/// The document is read only when the response and the title leave a marker possible: a
/// renderer just done loading answers late.
pub(crate) fn landed(
    connection: &mut Connection,
    tab: &Attached,
    response: Option<Value>,
    wait: Duration,
) -> Result<Option<(Challenge, String)>> {
    let started = Instant::now();
    if let Some(response) = &response
        && !may_show(connection, tab, response)?
    {
        return Ok(None);
    }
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

fn may_show(connection: &mut Connection, tab: &Attached, response: &Value) -> Result<bool> {
    let info = connection.call("Target.getTargetInfo", json!({}), Some(&tab.session))?;
    let title = crate::cdp::text(&info, "/targetInfo/title");
    let mut outside = Page::deserialize(response).unwrap_or_default();
    title.unwrap_or_default().clone_into(&mut outside.title);
    Ok(outside.marker().is_some())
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
