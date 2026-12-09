//! Bot challenges: telling a vendor's challenge page from the page a site meant to send, and
//! waiting a while for one to clear by itself. stophium detects challenges and never solves
//! them.

mod markers;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, Output, current};
use crate::failure::{Code, Failure, Ran, Result};
use crate::page;
use crate::tab::{self, Attached};
use markers::{Marker, Page};

/// How often a challenge is checked again while it may clear.
const POLL: Duration = Duration::from_millis(250);

/// Reads the markers in an isolated world, which the page's scripts cannot see.
/// `document.cookie` throws in a `data:` page.
const READ: &str = "function (selectors) {
  let cookies = '';
  try { cookies = document.cookie; } catch {}
  const navigation = performance.getEntriesByType('navigation')[0];
  return {
    matched: selectors.map((selector) => selector !== null && document.querySelector(selector) !== null),
    title: document.title,
    cookies,
    status: navigation ? navigation.responseStatus : 0,
    url: location.href,
    ready: document.readyState === 'complete',
  };
}";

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

/// A challenge that cleared by itself, and how long that took.
pub(crate) struct Cleared {
    marker: &'static Marker,
    waited: Duration,
}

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
        && !outside(connection, tab, response)?.may_show()
    {
        return Ok(None);
    }
    let mut headers = response.and_then(|response| response.get("headers").cloned());
    let first = match read(connection, tab, headers.as_ref()) {
        Err(failure) if failure.code == Code::Protocol => return Ok(None),
        first => first?,
    };
    let Some(mut shown) = first.marker() else {
        return Ok(None);
    };
    let mut url = first.url;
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
        let now = match read(connection, tab, headers.as_ref()) {
            Err(failure) if failure.code == Code::Protocol => continue,
            now => now?,
        };
        match now.marker() {
            Some(marker) => (shown, url) = (marker, now.url),
            None if now.ready => {
                let waited = started.elapsed();
                return Ok(Some(Cleared {
                    marker: shown,
                    waited,
                }));
            }
            None => {}
        }
    }
}

/// Adds a challenge that cleared by itself to the output of the command that loaded the page.
pub(crate) fn mention(mut output: Output, landed: Result<Option<Cleared>>) -> Result<Output> {
    let Some(cleared) = landed? else {
        return Ok(output);
    };
    let ms = millis(cleared.waited);
    output.text = format!("{}\nchallenge cleared by itself after {ms} ms", output.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("challenge".to_owned(), report(cleared.marker, true, ms));
    }
    Ok(output)
}

/// `stophium challenge`: the challenge the tab shows now. It reads the document alone, as the
/// headers of a response that came before the command are gone.
pub(crate) fn check(context: &Context) -> Result<Output> {
    let (mut record, mut connection, chosen) = current(context)?;
    let attached = tab::attach(&mut connection, &chosen)?;
    let page = read(&mut connection, &attached, None)?;
    record.tab = Some(chosen.id.clone());
    context.store.save(&context.session, &record)?;
    let shown = page.marker();
    Ok(Output {
        text: shown.map_or_else(|| "none".to_owned(), ToString::to_string),
        json: json!({
            "tab": chosen.short_id(),
            "url": page.url,
            "challenge": shown.map(Marker::json),
        }),
    })
}

/// What the browser knows of the page without asking it: the response's status and headers,
/// and the tab's title.
fn outside(connection: &mut Connection, tab: &Attached, response: &Value) -> Result<Page> {
    let info = connection.call("Target.getTargetInfo", json!({}), Some(&tab.session))?;
    let title = info.pointer("/targetInfo/title").and_then(Value::as_str);
    let status = response.get("status").and_then(Value::as_u64);
    Ok(Page {
        headers: response.get("headers").cloned().unwrap_or_default(),
        status: status
            .and_then(|status| u16::try_from(status).ok())
            .unwrap_or_default(),
        title: title.unwrap_or_default().to_owned(),
        ..Page::default()
    })
}

fn read(connection: &mut Connection, tab: &Attached, headers: Option<&Value>) -> Result<Page> {
    let session = Some(tab.session.as_str());
    let world = json!({"frameId": tab.frame, "worldName": ""});
    let world = connection.call("Page.createIsolatedWorld", world, session)?;
    let call = json!({
        "functionDeclaration": READ,
        "executionContextId": world.get("executionContextId"),
        "arguments": [{"value": markers::selectors()}],
        "returnByValue": true,
    });
    let reply = connection.call("Runtime.callFunctionOn", call, session)?;
    let value = reply
        .pointer("/result/value")
        .filter(|_| reply.get("exceptionDetails").is_none());
    let mut page: Page = value
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .ok_or_else(|| {
            Failure::new(
                Code::Protocol,
                "the challenge check could not read the page",
            )
        })?;
    page.headers = headers.cloned().unwrap_or_default();
    Ok(page)
}

fn challenged(marker: &Marker, url: &str, waited: Duration) -> Failure {
    let ms = millis(waited);
    let message = format!("challenged by {marker} at {url}: not cleared after {ms} ms");
    Failure {
        ran: Ran::Yes,
        extra: Some(json!({"challenge": report(marker, false, ms)})),
        ..Failure::new(Code::Challenged, message)
    }
}

fn report(marker: &Marker, cleared: bool, waited_ms: u64) -> Value {
    let mut report = marker.json();
    if let Some(fields) = report.as_object_mut() {
        fields.insert("cleared".to_owned(), cleared.into());
        fields.insert("waited_ms".to_owned(), waited_ms.into());
    }
    report
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Reads a duration in whole milliseconds or seconds, such as `500ms` or `15s`.
fn duration(text: &str) -> std::result::Result<Duration, String> {
    let digits = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(digits);
    match (number.parse(), unit) {
        (Ok(ms), "ms") => Ok(Duration::from_millis(ms)),
        (Ok(seconds), "s") => Ok(Duration::from_secs(seconds)),
        _ => Err(format!("`{text}` is not a duration such as 15s or 500ms")),
    }
}
