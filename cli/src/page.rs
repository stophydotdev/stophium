//! Moving a tab and capturing it. Nothing here runs script in the page.

use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::cdp::{Connection, Event};
use crate::failure::{Code, Failure, Result};
use crate::tab::{self, Attached, field};

/// How long a navigation may take to reach its load event.
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// Opens `url` in the tab and waits for that document's load event. Returns the response the
/// document came in, as `Network.Response`, when one came.
pub(crate) fn goto(
    connection: &mut Connection,
    tab: &Attached,
    url: &str,
) -> Result<Option<Value>> {
    tab::watch_lifecycle(connection, tab)?;
    watch_responses(connection, tab)?;
    let navigated = connection.call("Page.navigate", json!({"url": url}), Some(&tab.session))?;
    if let Some(error) = navigated
        .get("errorText")
        .and_then(Value::as_str)
        .filter(|error| !error.is_empty())
    {
        return Err(Failure::new(Code::Navigation, format!("{url}: {error}")));
    }
    let Some(loader) = navigated.get("loaderId").and_then(Value::as_str) else {
        return Ok(None);
    };
    arrive(
        connection,
        tab,
        |event| {
            event.method == "Page.lifecycleEvent"
                && event.session.as_deref() == Some(&tab.session)
                && text(event, "name") == Some("load")
                && text(event, "frameId") == Some(&tab.frame)
                && text(event, "loaderId") == Some(loader)
        },
        &format!("load {url}"),
    )
}

/// Goes `delta` entries through the tab's history: -1 is back, 1 is forward. Returns the
/// response the document came in, when one came.
pub(crate) fn history(
    connection: &mut Connection,
    tab: &Attached,
    delta: i64,
) -> Result<Option<Value>> {
    let session = Some(tab.session.as_str());
    let history = connection.call("Page.getNavigationHistory", json!({}), session)?;
    let current = history.get("currentIndex").and_then(Value::as_i64);
    let entries = history.get("entries").and_then(Value::as_array);
    let entry = current
        .and_then(|current| usize::try_from(current.checked_add(delta)?).ok())
        .and_then(|index| entries?.get(index))
        .and_then(|entry| entry.get("id").and_then(Value::as_i64))
        .ok_or_else(|| {
            let way = if delta < 0 { "back" } else { "forward" };
            Failure::new(Code::Navigation, format!("there is no page to go {way} to"))
        })?;
    watch_responses(connection, tab)?;
    connection.call(
        "Page.navigateToHistoryEntry",
        json!({"entryId": entry}),
        session,
    )?;
    settle(connection, tab, if delta < 0 { "back" } else { "forward" })
}

pub(crate) fn reload(connection: &mut Connection, tab: &Attached) -> Result<Option<Value>> {
    watch_responses(connection, tab)?;
    connection.call("Page.reload", json!({}), Some(&tab.session))?;
    settle(connection, tab, "reload")
}

/// Waits for the main frame to finish loading. A same-document move and a page restored from
/// the back-forward cache have no load event, so those count as settled too.
fn settle(connection: &mut Connection, tab: &Attached, what: &str) -> Result<Option<Value>> {
    arrive(
        connection,
        tab,
        |event| {
            let main = text(event, "frameId") == Some(&tab.frame)
                || event.params.pointer("/frame/id").and_then(Value::as_str) == Some(&tab.frame);
            event.session.as_deref() == Some(&tab.session)
                && match event.method.as_str() {
                    "Page.loadEventFired" => true,
                    "Page.navigatedWithinDocument" => main,
                    "Page.frameNavigated" => {
                        main && text(event, "type") == Some("BackForwardCacheRestore")
                    }
                    _ => false,
                }
        },
        what,
    )
}

/// Turns on `Network.responseReceived`, for [`arrive`] to read the new document's response.
/// Nothing waits for the answer: a session runs its commands in order, and a page that
/// reports no response still loads.
pub(crate) fn watch_responses(connection: &mut Connection, tab: &Attached) -> Result<()> {
    connection.send("Network.enable", json!({}), Some(&tab.session))?;
    Ok(())
}

/// Waits for `done`, and returns the response of the main frame's new document when it came
/// first. Network events stop once it came, as the page's own requests would
/// flood the connection, unless a byte cap is counting them.
fn arrive(
    connection: &mut Connection,
    tab: &Attached,
    done: impl Fn(&Event) -> bool,
    what: &str,
) -> Result<Option<Value>> {
    let deadline = Instant::now() + LOAD_TIMEOUT;
    let first = connection.wait_for(
        |event| is_document(event, tab) || done(event),
        LOAD_TIMEOUT,
        what,
    )?;
    if !connection.metering() {
        connection.send("Network.disable", json!({}), Some(&tab.session))?;
    }
    if !is_document(&first, tab) {
        return Ok(None);
    }
    connection.wait_for(
        done,
        deadline.saturating_duration_since(Instant::now()),
        what,
    )?;
    Ok(first.params.get("response").cloned())
}

/// Whether the event is the response of a new document in the tab's main frame.
pub(crate) fn is_document(event: &Event, tab: &Attached) -> bool {
    event.method == "Network.responseReceived"
        && event.session.as_deref() == Some(&tab.session)
        && text(event, "type") == Some("Document")
        && text(event, "frameId") == Some(&tab.frame)
}

/// A PNG of the viewport, or of the whole page when `full` is set.
pub(crate) fn screenshot(
    connection: &mut Connection,
    tab: &Attached,
    full: bool,
) -> Result<Vec<u8>> {
    let session = Some(tab.session.as_str());
    let mut params = json!({"format": "png", "optimizeForSpeed": true});
    if full {
        let metrics = connection.call("Page.getLayoutMetrics", json!({}), session)?;
        let size = |name| metrics.pointer(&format!("/cssContentSize/{name}")).cloned();
        let (Some(width), Some(height)) = (size("width"), size("height")) else {
            return Err(Failure::new(
                Code::Protocol,
                "Page.getLayoutMetrics returned no size",
            ));
        };
        params = json!({
            "format": "png",
            "optimizeForSpeed": true,
            "captureBeyondViewport": true,
            "clip": {"x": 0, "y": 0, "width": width, "height": height, "scale": 1},
        });
    }
    let captured = connection.call("Page.captureScreenshot", params, session)?;
    STANDARD
        .decode(field(&captured, "/data", "Page.captureScreenshot")?)
        .map_err(|error| Failure::new(Code::Protocol, format!("screenshot: {error}")))
}

fn text<'e>(event: &'e Event, name: &str) -> Option<&'e str> {
    event.params.get(name).and_then(Value::as_str)
}
