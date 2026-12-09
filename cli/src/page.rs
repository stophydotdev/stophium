//! Moving a tab and capturing it. Nothing here runs script in the page.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::cdp::{Connection, Event};
use crate::failure::{Code, Failure, Result};
use crate::tab::{self, Attached, field};

/// How long a navigation may take to reach its load event.
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// Opens `url` in the tab and waits for that document's load event.
pub(crate) fn goto(connection: &mut Connection, tab: &Attached, url: &str) -> Result<()> {
    tab::watch_lifecycle(connection, tab)?;
    let navigated = connection.call("Page.navigate", json!({"url": url}), Some(&tab.session))?;
    if let Some(error) = navigated
        .get("errorText")
        .and_then(Value::as_str)
        .filter(|error| !error.is_empty())
    {
        return Err(Failure::new(Code::Navigation, format!("{url}: {error}")));
    }
    let Some(loader) = navigated.get("loaderId").and_then(Value::as_str) else {
        return Ok(());
    };
    connection.wait_for(
        |event| {
            event.method == "Page.lifecycleEvent"
                && event.session.as_deref() == Some(&tab.session)
                && text(event, "name") == Some("load")
                && text(event, "frameId") == Some(&tab.frame)
                && text(event, "loaderId") == Some(loader)
        },
        LOAD_TIMEOUT,
        &format!("load {url}"),
    )?;
    Ok(())
}

/// Goes `delta` entries through the tab's history: -1 is back, 1 is forward.
pub(crate) fn history(connection: &mut Connection, tab: &Attached, delta: i64) -> Result<()> {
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
    connection.call(
        "Page.navigateToHistoryEntry",
        json!({"entryId": entry}),
        session,
    )?;
    settle(connection, tab, if delta < 0 { "back" } else { "forward" })
}

pub(crate) fn reload(connection: &mut Connection, tab: &Attached) -> Result<()> {
    connection.call("Page.reload", json!({}), Some(&tab.session))?;
    settle(connection, tab, "reload")
}

/// Waits for the main frame to finish loading. A same-document move and a page restored from
/// the back-forward cache have no load event, so those count as settled too.
fn settle(connection: &mut Connection, tab: &Attached, what: &str) -> Result<()> {
    connection.wait_for(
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
        LOAD_TIMEOUT,
        what,
    )?;
    Ok(())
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
