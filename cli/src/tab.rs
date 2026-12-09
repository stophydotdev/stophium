//! Tabs: listing them, picking one by a short id, and attaching to it.

use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};

/// How many characters of a tab's id the CLI prints. Any unique prefix selects the tab.
const SHORT_ID: usize = 8;

const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_POLL: Duration = Duration::from_millis(20);

/// A tab as Chromium lists it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Tab {
    #[serde(rename = "targetId")]
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) title: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "browserContextId", default)]
    pub(crate) context: Option<String>,
}

impl Tab {
    pub(crate) fn short_id(&self) -> &str {
        short(&self.id)
    }

    pub(crate) fn json(&self) -> Value {
        json!({"tab": self.short_id(), "url": self.url, "title": self.title})
    }
}

/// The part of a tab's id the CLI prints.
pub(crate) fn short(id: &str) -> &str {
    id.get(..SHORT_ID).unwrap_or(id)
}

/// Every open tab, in Chromium's order.
pub(crate) fn list(connection: &mut Connection) -> Result<Vec<Tab>> {
    let reply = connection.call("Target.getTargets", json!({}), None)?;
    let targets: Vec<Tab> =
        serde_json::from_value(reply.get("targetInfos").cloned().unwrap_or(Value::Null))
            .map_err(|error| Failure::new(Code::Protocol, format!("Target.getTargets: {error}")))?;
    Ok(targets
        .into_iter()
        .filter(|tab| tab.kind == "page")
        .collect())
}

/// The open tabs in the browser context `id`, or in every context for `None`.
pub(crate) fn list_in(connection: &mut Connection, id: Option<&str>) -> Result<Vec<Tab>> {
    let mut tabs = list(connection)?;
    tabs.retain(|tab| id.is_none() || tab.context.as_deref() == id);
    Ok(tabs)
}

/// The tab named by `wanted`, a prefix of its id; else the last tab used; else the first.
pub(crate) fn pick(tabs: &[Tab], wanted: Option<&str>, last: Option<&str>) -> Result<Tab> {
    if let Some(prefix) = wanted {
        let prefix = prefix.to_ascii_uppercase();
        let mut matches = tabs.iter().filter(|tab| tab.id.starts_with(&prefix));
        return match (matches.next(), matches.next()) {
            (Some(tab), None) if !prefix.is_empty() => Ok(tab.clone()),
            (Some(_), _) => Err(Failure::new(
                Code::NoTab,
                format!("`{prefix}` matches more than one tab: give more of its id"),
            )),
            (None, _) => Err(Failure::new(Code::NoTab, format!("no tab `{prefix}`"))),
        };
    }
    last.and_then(|id| tabs.iter().find(|tab| tab.id == id))
        .or_else(|| tabs.first())
        .cloned()
        .ok_or_else(|| Failure::new(Code::NoTab, "the browser has no open tab"))
}

/// A DevTools session on one tab, with page events turned on.
pub(crate) struct Attached {
    pub(crate) session: String,
    pub(crate) frame: String,
}

pub(crate) fn attach(connection: &mut Connection, tab: &Tab) -> Result<Attached> {
    let session = connection.attach(&tab.id)?;
    connection.call("Page.enable", json!({}), Some(&session))?;
    let tree = connection.call("Page.getFrameTree", json!({}), Some(&session))?;
    let frame = field(&tree, "/frameTree/frame/id", "Page.getFrameTree")?;
    Ok(Attached { session, frame })
}

/// Turns on `Page.lifecycleEvent`. Chromium first repeats the states the tab's documents
/// already reached, so only commands that wait for one turn it on.
pub(crate) fn watch_lifecycle(connection: &mut Connection, tab: &Attached) -> Result<()> {
    connection.call(
        "Page.setLifecycleEventsEnabled",
        json!({"enabled": true}),
        Some(&tab.session),
    )?;
    Ok(())
}

/// Opens a tab in the browser context `within`, or in the default one for `None`.
pub(crate) fn create(connection: &mut Connection, url: &str, within: Option<&str>) -> Result<Tab> {
    let params = match within {
        Some(context) => json!({"url": url, "browserContextId": context}),
        None => json!({"url": url}),
    };
    let created = connection.call("Target.createTarget", params, None)?;
    let id = field(&created, "/targetId", "Target.createTarget")?;
    list(connection)?
        .into_iter()
        .find(|tab| tab.id == id)
        .ok_or_else(|| Failure::maybe_ran(Code::NoTab, "the new tab closed at once"))
}

/// Closes the tab and returns once Chromium no longer lists it: `Target.closeTarget` answers
/// before the tab is gone.
pub(crate) fn close(connection: &mut Connection, tab: &Tab) -> Result<()> {
    connection.call("Target.closeTarget", json!({"targetId": tab.id}), None)?;
    let started = Instant::now();
    while list(connection)?.iter().any(|open| open.id == tab.id) {
        if started.elapsed() > CLOSE_TIMEOUT {
            return Err(Failure::maybe_ran(
                Code::Timeout,
                format!("close tab {}", tab.short_id()),
            ));
        }
        thread::sleep(CLOSE_POLL);
    }
    Ok(())
}

/// Brings the tab to the front with the keyboard focus, as a person's click on it does, so
/// its page reads `document.hasFocus()` as true. `Target.activateTarget` only switches tabs,
/// and a browser started with DevTools gives its first tab no focus at all.
pub(crate) fn focus(connection: &mut Connection, tab: &Attached) -> Result<()> {
    connection.call("Page.bringToFront", json!({}), Some(&tab.session))?;
    Ok(())
}

pub(crate) fn field(reply: &Value, pointer: &str, method: &str) -> Result<String> {
    reply
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Failure::new(Code::Protocol, format!("{method} returned no {pointer}")))
}

#[cfg(test)]
mod tests {
    use super::{Tab, pick};
    use crate::failure::Code;

    fn tab(id: &str) -> Tab {
        Tab {
            id: id.to_owned(),
            url: "about:blank".to_owned(),
            title: String::new(),
            kind: "page".to_owned(),
            context: None,
        }
    }

    #[test]
    fn tabs_are_picked_by_prefix_then_last_used_then_first() {
        let tabs = [tab("AB12CD34EF"), tab("AB99"), tab("C0FFEE")];
        assert_eq!(pick(&tabs, Some("c0f"), None).unwrap().id, "C0FFEE");
        assert_eq!(pick(&tabs, None, Some("AB99")).unwrap().id, "AB99");
        assert_eq!(pick(&tabs, None, Some("GONE")).unwrap().id, "AB12CD34EF");
        assert_eq!(pick(&tabs, Some("AB"), None).unwrap_err().code, Code::NoTab);
        assert_eq!(pick(&tabs, Some("FF"), None).unwrap_err().code, Code::NoTab);
        assert_eq!(pick(&[], None, None).unwrap_err().code, Code::NoTab);
        assert_eq!(tabs[0].short_id(), "AB12CD34");
    }
}
