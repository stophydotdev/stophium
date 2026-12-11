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

use crate::cdp::Connection;
use crate::commands::{Context, Output, current_attached};
use crate::failure::{Code, Failure, Ran, Result};
use crate::limit;
use crate::page;
use crate::tab::{self, Attached};

/// How often a challenge is checked again while it may clear.
const POLL: Duration = Duration::from_millis(250);

/// Reads the markers in an isolated world, which the page's scripts cannot see.
/// `document.cookie` throws in a `data:` page.
const READ: &str = include_str!("challenge/read.js");

/// How long a command that loads a page waits for a challenge on it to clear by itself.
#[derive(clap::Args, Clone, Copy, Debug)]
pub(crate) struct Wait {
    /// How long to wait for a bot challenge to clear by itself, such as `15s` or `500ms`.
    #[arg(
        long = "challenge-wait",
        value_name = "DURATION",
        default_value = "15s",
        value_parser = duration
    )]
    pub(crate) wait: Duration,
}

impl Default for Wait {
    fn default() -> Self {
        Self {
            wait: Duration::from_secs(15),
        }
    }
}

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

/// A challenge that cleared by itself, how long that took, and the `Network.responseReceived`
/// of the last document the tab loaded meanwhile, if it loaded one.
pub(crate) struct Cleared(Marker, Duration, Option<Value>);

impl Cleared {
    /// The `Network.responseReceived` of the last document the tab loaded while it cleared.
    pub(crate) fn document(&self) -> Option<Value> {
        self.2.clone()
    }
}

/// Checks the page the tab landed on, given the `Network.responseReceived` its document came
/// in, and waits up to `wait` for a challenge to clear by itself. `None` for a page with no
/// challenge; a `challenged` failure for one that did not clear. The document is read only
/// when the response and the title leave a marker possible: a renderer just done loading
/// answers late.
pub(crate) fn landed(
    connection: &mut Connection,
    tab: &Attached,
    document: Option<&Value>,
    wait: Duration,
) -> Result<Option<Cleared>> {
    let started = Instant::now();
    let response = document.and_then(|document| document.get("response"));
    if let Some(response) = response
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
    let mut last = None;
    loop {
        let left = wait.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Err(challenged(&shown, &url, started.elapsed()));
        }
        let next = |event: &_| page::is_document(event, tab);
        match connection.wait_for(next, POLL.min(left), "a new document") {
            Ok(event) => {
                headers = event.params.pointer("/response/headers").cloned();
                last = Some(event.params);
            }
            Err(failure) if failure.code == Code::Timeout => {}
            Err(failure) => return Err(failure),
        }
        match read(connection, tab, headers.as_ref()) {
            Err(failure) if failure.code == Code::Protocol => {}
            Err(failure) => return Err(failure),
            Ok(now) => match now.marker() {
                Some(marker) => (shown, url) = (marker, now.url),
                None if now.ready => return Ok(Some(Cleared(shown, started.elapsed(), last))),
                None => {}
            },
        }
    }
}

/// Adds a challenge that cleared by itself to the output of the command that loaded the page.
pub(crate) fn mention(mut output: Output, landed: Result<Option<Cleared>>) -> Result<Output> {
    let Some(Cleared(marker, waited, _)) = landed? else {
        return Ok(output);
    };
    let ms = waited.as_millis();
    output.text = format!("{}\nchallenge cleared by itself after {ms} ms", output.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("challenge".to_owned(), report(&marker, Some((true, ms))));
    }
    Ok(output)
}

/// `stophium challenge`: the challenge the tab shows now. It reads the document alone, as the
/// headers of a response that came before the command are gone.
pub(crate) fn check(context: &Context) -> Result<Output> {
    let (mut record, mut connection, chosen, attached) = current_attached(context)?;
    tab::enable(&mut connection, &attached)?;
    let page = read(&mut connection, &attached, None)?;
    context.keep(&mut record, &chosen.id)?;
    let shown = page.marker();
    Ok(Output {
        text: shown.as_ref().map_or_else(|| "none".to_owned(), named),
        json: json!({
            "tab": chosen.short_id(),
            "url": page.url,
            "challenge": shown.map(|marker| report(&marker, None)),
        }),
    })
}

/// Whether some marker may show once the document is read, judged from the response it came
/// in and the tab's title alone.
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

fn challenged(marker: &Marker, url: &str, waited: Duration) -> Failure {
    let (ms, named) = (waited.as_millis(), named(marker));
    let message = format!("challenged by {named} at {url}: not cleared after {ms} ms");
    Failure {
        ran: Ran::Yes,
        extra: Some(json!({"challenge": report(marker, Some((false, ms)))})),
        ..Failure::new(Code::Challenged, message)
    }
}

/// The marker as `vendor (kind)`.
fn named(marker: &Marker) -> String {
    format!("{} ({})", marker.vendor, marker.kind)
}

/// The marker's vendor and kind, with whether it cleared and how long the command waited.
fn report(marker: &Marker, waited: Option<(bool, u128)>) -> Value {
    let mut report = json!({"vendor": marker.vendor, "kind": marker.kind});
    if let (Some(fields), Some((cleared, ms))) = (report.as_object_mut(), waited) {
        fields.insert("cleared".to_owned(), cleared.into());
        fields.insert("waited_ms".to_owned(), json!(ms));
    }
    report
}

/// Reads a duration in whole milliseconds or seconds, such as `500ms` or `15s`.
fn duration(text: &str) -> std::result::Result<Duration, String> {
    let ms = limit::amount(text, &[("s", 1_000), ("ms", 1)]);
    ms.map(Duration::from_millis)
        .ok_or_else(|| format!("`{text}` is not a duration such as 15s or 500ms"))
}
