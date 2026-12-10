//! Moving a tab and capturing it. Nothing here runs script in the page.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cdp::{Connection, Event, text};
use crate::failure::{Code, Failure, Result};
use crate::tab::{self, Attached};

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
    if let Some(error) = text(&navigated, "/errorText").filter(|error| !error.is_empty()) {
        return Err(Failure::new(Code::Navigation, format!("{url}: {error}")));
    }
    let Some(loader) = text(&navigated, "/loaderId") else {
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
        ("/name", name),
        ("/frameId", &tab.id),
        ("/loaderId", loader),
    ];
    move |event| {
        event.method == "Page.lifecycleEvent"
            && event.session.as_deref() == Some(&tab.session)
            && wanted
                .iter()
                .all(|(key, value)| text(&event.params, key) == Some(value))
    }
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
/// connection.
fn arrive(
    connection: &mut Connection,
    tab: &Attached,
    done: impl Fn(&Event) -> bool,
    what: &str,
) -> Result<Option<Value>> {
    let deadline = Instant::now() + LOAD_TIMEOUT;
    let wanted = |event: &Event| is_document(event, tab) || done(event);
    let first = connection.wait_for(wanted, LOAD_TIMEOUT, what)?;
    connection.send("Network.disable", json!({}), Some(&tab.session))?;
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
        && text(&event.params, "/type") == Some("Document")
        && text(&event.params, "/frameId") == Some(&tab.id)
}
