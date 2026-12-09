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
    if let Some(error) = text(&navigated, "errorText").filter(|error| !error.is_empty()) {
        return Err(Failure::new(Code::Navigation, format!("{url}: {error}")));
    }
    let Some(loader) = text(&navigated, "loaderId") else {
        return Ok(None);
    };
    let what = format!("load {url}");
    arrive(connection, tab, lifecycle(tab, "load", loader), &what)
}

/// Whether `event` says the document `loader` in the tab's main frame reached the lifecycle
/// state `name`, such as `load`.
pub(crate) fn lifecycle<'a>(
    tab: &'a Attached,
    name: &'a str,
    loader: &'a str,
) -> impl Fn(&Event) -> bool + 'a {
    let wanted = [
        ("name", name),
        ("frameId", &tab.frame),
        ("loaderId", loader),
    ];
    move |event| {
        event.method == "Page.lifecycleEvent"
            && event.session.as_deref() == Some(&tab.session)
            && wanted
                .iter()
                .all(|(key, value)| text(&event.params, key) == Some(value))
    }
}

/// Goes `delta` entries through the tab's history: -1 is back, 1 is forward. Returns the
/// response the document came in, when one came.
pub(crate) fn history(
    connection: &mut Connection,
    tab: &Attached,
    delta: i64,
) -> Result<Option<Value>> {
    let session = Some(tab.session.as_str());
    let way = if delta < 0 { "back" } else { "forward" };
    let entries = connection.call("Page.getNavigationHistory", json!({}), session)?;
    let index = entries.get("currentIndex").and_then(Value::as_i64);
    let index = index.and_then(|current| current.checked_add(delta));
    let entry = index.and_then(|index| entries.pointer(&format!("/entries/{index}/id"))?.as_i64());
    let entry = entry.ok_or_else(|| {
        Failure::new(Code::Navigation, format!("there is no page to go {way} to"))
    })?;
    watch_responses(connection, tab)?;
    let params = json!({"entryId": entry});
    connection.call("Page.navigateToHistoryEntry", params, session)?;
    settle(connection, tab, way)
}

pub(crate) fn reload(connection: &mut Connection, tab: &Attached) -> Result<Option<Value>> {
    watch_responses(connection, tab)?;
    connection.call("Page.reload", json!({}), Some(&tab.session))?;
    settle(connection, tab, "reload")
}

/// Waits for the main frame to finish loading. A same-document move and a page restored from
/// the back-forward cache have no load event, so those count as settled too.
fn settle(connection: &mut Connection, tab: &Attached, what: &str) -> Result<Option<Value>> {
    let settled = |event: &Event| {
        let params = &event.params;
        let frame = text(params, "frameId").or_else(|| params.pointer("/frame/id")?.as_str());
        let main = frame == Some(&tab.frame);
        event.session.as_deref() == Some(&tab.session)
            && match event.method.as_str() {
                "Page.loadEventFired" => true,
                "Page.navigatedWithinDocument" => main,
                "Page.frameNavigated" => {
                    main && text(params, "type") == Some("BackForwardCacheRestore")
                }
                _ => false,
            }
    };
    arrive(connection, tab, settled, what)
}

/// Turns on `Network.responseReceived`, for [`arrive`] to read the new document's response.
/// Nothing waits for the answer: a session runs its commands in order, and a page that
/// reports no response still loads.
pub(crate) fn watch_responses(connection: &mut Connection, tab: &Attached) -> Result<()> {
    connection.send("Network.enable", json!({}), Some(&tab.session))?;
    Ok(())
}

/// Waits for `done`, and returns the response of the main frame's new document when it came
/// first. Network events stop once it came, as the page's own requests would flood the
/// connection, unless a byte cap is counting them.
fn arrive(
    connection: &mut Connection,
    tab: &Attached,
    done: impl Fn(&Event) -> bool,
    what: &str,
) -> Result<Option<Value>> {
    let deadline = Instant::now() + LOAD_TIMEOUT;
    let wanted = |event: &Event| is_document(event, tab) || done(event);
    let first = connection.wait_for(wanted, LOAD_TIMEOUT, what)?;
    if !connection.metering() {
        connection.send("Network.disable", json!({}), Some(&tab.session))?;
    }
    if !is_document(&first, tab) {
        return Ok(None);
    }
    let left = deadline.saturating_duration_since(Instant::now());
    connection.wait_for(done, left, what)?;
    Ok(first.params.get("response").cloned())
}

/// Whether the event is the response of a new document in the tab's main frame.
pub(crate) fn is_document(event: &Event, tab: &Attached) -> bool {
    event.method == "Network.responseReceived"
        && event.session.as_deref() == Some(&tab.session)
        && text(&event.params, "type") == Some("Document")
        && text(&event.params, "frameId") == Some(&tab.frame)
}

/// A PNG of the viewport, or of the whole page when `full` is set.
pub(crate) fn screenshot(
    connection: &mut Connection,
    tab: &Attached,
    full: bool,
) -> Result<Vec<u8>> {
    let mut params = json!({"format": "png", "optimizeForSpeed": true});
    if full {
        let (width, height) = content_size(connection, tab)?;
        let clip = json!({"x": 0, "y": 0, "width": width, "height": height, "scale": 1});
        params = json!({"format": "png", "optimizeForSpeed": true, "captureBeyondViewport": true, "clip": clip});
    }
    let captured = connection.call("Page.captureScreenshot", params, Some(&tab.session))?;
    decode(&captured, "Page.captureScreenshot", "screenshot")
}

/// The width and height of the tab's whole page, in CSS pixels.
pub(crate) fn content_size(connection: &mut Connection, tab: &Attached) -> Result<(f64, f64)> {
    let metrics = connection.call("Page.getLayoutMetrics", json!({}), Some(&tab.session))?;
    let size = |name| {
        metrics
            .pointer(&format!("/cssContentSize/{name}"))?
            .as_f64()
    };
    let size = size("width").zip(size("height"));
    size.ok_or_else(|| Failure::new(Code::Protocol, "Page.getLayoutMetrics returned no size"))
}

/// The bytes of the base64 `data` in the reply to `method`, a capture of `what`.
pub(crate) fn decode(reply: &Value, method: &str, what: &str) -> Result<Vec<u8>> {
    let data = STANDARD.decode(field(reply, "/data", method)?);
    data.map_err(|error| Failure::new(Code::Protocol, format!("{what}: {error}")))
}

fn text<'v>(value: &'v Value, name: &str) -> Option<&'v str> {
    value.get(name)?.as_str()
}
