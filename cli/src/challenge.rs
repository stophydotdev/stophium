//! Bot challenges: telling a vendor's challenge page from the page a site meant to send, and
//! waiting a while for one to clear by itself. stophium detects challenges and never solves
//! them.
//!
//! The table of signs that give each vendor's challenge away is `stophium_core::challenge`'s,
//! which Stophy shares. This module reads the document for the signs a browser sees and asks
//! the table which challenge they show.

#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use stophium_core::challenge::{self, Entry, Scope};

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
    /// Whether each of the table's selectors matches, in order; empty before the document is
    /// read.
    matched: Vec<bool>,
    url: String,
    /// Whether the document finished loading.
    ready: bool,
}

impl Page {
    /// Hands what the page shows to the table. Cookies and elements count as unread while
    /// `matched` is empty.
    fn ask<T>(&self, ask: impl FnOnce(&challenge::Page<'_>) -> T) -> T {
        let headers = self.headers.as_object().into_iter().flatten();
        let headers: Vec<_> = headers
            .filter_map(|(name, value)| Some((name.as_str(), value.as_str()?)))
            .collect();
        let cookies: Vec<_> = (self.cookies.split(';'))
            .filter_map(|cookie| cookie.split('=').next())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .collect();
        let selectors = challenge::selectors();
        let matched = selectors.iter().zip(&self.matched);
        let dom: Vec<_> = matched
            .filter(|(_, found)| **found)
            .map(|(selector, _)| *selector)
            .collect();
        let read = !self.matched.is_empty();
        ask(&challenge::Page {
            status: u16::try_from(self.status).unwrap_or(0),
            headers: &headers,
            cookies: read.then_some(cookies.as_slice()),
            title: &self.title,
            html: None,
            dom: read.then_some(dom.as_slice()),
        })
    }

    /// The first entry the read page shows.
    fn marker(&self) -> Option<&'static Entry> {
        self.ask(|page| challenge::detect(page, Scope::Vendors))
    }
}

/// A challenge that cleared by itself, and how long that took.
pub(crate) struct Cleared(&'static Entry, Duration);

/// Checks the page the tab landed on, given the response its document came in, and waits up
/// to `wait` for a challenge to clear by itself. `None` for a page with no challenge; a
/// `challenged` failure for one that did not clear. The document is read only when the
/// response and the title leave a marker possible: a renderer just done loading answers late.
pub(crate) fn landed(
    connection: &mut Connection,
    tab: &Attached,
    response: Option<Value>,
    wait: Duration,
) -> Result<Option<Cleared>> {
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
            return Err(challenged(shown, &url, started.elapsed()));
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
                None if now.ready => return Ok(Some(Cleared(shown, started.elapsed()))),
                None => {}
            },
        }
    }
}

/// Adds a challenge that cleared by itself to the output of the command that loaded the page.
pub(crate) fn mention(mut output: Output, landed: Result<Option<Cleared>>) -> Result<Output> {
    let Some(Cleared(marker, waited)) = landed? else {
        return Ok(output);
    };
    let ms = waited.as_millis();
    output.text = format!("{}\nchallenge cleared by itself after {ms} ms", output.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("challenge".to_owned(), report(marker, Some((true, ms))));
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
        text: shown.map_or_else(|| "none".to_owned(), named),
        json: json!({
            "tab": chosen.short_id(),
            "url": page.url,
            "challenge": shown.map(|marker| report(marker, None)),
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
    Ok(outside.ask(|page| challenge::possible(page, Scope::Vendors)))
}

fn read(connection: &mut Connection, tab: &Attached, headers: Option<&Value>) -> Result<Page> {
    let session = Some(tab.session.as_str());
    let world = json!({"frameId": tab.id, "worldName": ""});
    let world = connection.call("Page.createIsolatedWorld", world, session)?;
    let selectors = challenge::selectors();
    let call = json!({
        "functionDeclaration": READ,
        "executionContextId": world.get("executionContextId"),
        "arguments": [{"value": selectors}],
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

fn challenged(marker: &Entry, url: &str, waited: Duration) -> Failure {
    let (ms, named) = (waited.as_millis(), named(marker));
    let message = format!("challenged by {named} at {url}: not cleared after {ms} ms");
    Failure {
        ran: Ran::Yes,
        extra: Some(json!({"challenge": report(marker, Some((false, ms)))})),
        ..Failure::new(Code::Challenged, message)
    }
}

/// The marker as `vendor (kind)`.
fn named(marker: &Entry) -> String {
    format!("{} ({})", marker.vendor, marker.kind)
}

/// The marker's vendor and kind, with whether it cleared and how long the command waited.
fn report(marker: &Entry, waited: Option<(bool, u128)>) -> Value {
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
