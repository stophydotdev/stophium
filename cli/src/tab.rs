//! Tabs: listing them, picking one by a short id, and attaching to it.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};

/// How many characters of a tab's id the CLI prints. Any unique prefix selects the tab.
const SHORT_ID: usize = 8;

/// A tab as Chromium lists it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Tab {
    #[serde(rename = "targetId")]
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) title: String,
    #[serde(rename = "type")]
    kind: String,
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

/// The open tabs, in Chromium's order.
pub(crate) fn list(connection: &mut Connection) -> Result<Vec<Tab>> {
    let targets = connection.call_as("Target.getTargets", json!({}), None)?;
    Ok(pages(targets))
}

#[derive(Deserialize)]
struct Targets {
    #[serde(rename = "targetInfos")]
    tabs: Vec<Tab>,
}

/// The tabs among `targets`.
fn pages(targets: Targets) -> Vec<Tab> {
    let mut tabs = targets.tabs;
    tabs.retain(|tab| tab.kind == "page");
    tabs
}

/// The tab named by `wanted`, a prefix of its id; else the last tab used; else the first.
pub(crate) fn pick(tabs: &[Tab], wanted: Option<&str>, last: Option<&str>) -> Result<Tab> {
    let Some(prefix) = wanted.map(str::to_ascii_uppercase) else {
        let tab = last.and_then(|id| tabs.iter().find(|tab| tab.id == id));
        let tab = tab.or_else(|| tabs.first()).cloned();
        return tab.ok_or_else(|| Failure::new(Code::NoTab, "the browser has no open tab"));
    };
    let mut matches = tabs.iter().filter(|tab| tab.id.starts_with(&prefix));
    match (matches.next(), matches.next()) {
        (Some(tab), None) if !prefix.is_empty() => Ok(tab.clone()),
        (Some(_), _) => Err(Failure::new(
            Code::NoTab,
            format!("`{prefix}` matches more than one tab: give more of its id"),
        )),
        (None, _) => Err(Failure::new(Code::NoTab, format!("no tab `{prefix}`"))),
    }
}

/// A DevTools session on one tab, and the tab's id, which Chromium also gives the tab's main
/// frame.
#[derive(Clone)]
pub(crate) struct Attached {
    pub(crate) session: String,
    pub(crate) id: String,
}

/// Turns page events on in the tab and waits until they are.
pub(crate) fn enable(connection: &mut Connection, tab: &Attached) -> Result<()> {
    connection.call("Page.enable", json!({}), Some(&tab.session))?;
    Ok(())
}

/// Turns on `Page.lifecycleEvent`. Chromium first repeats the states the tab's documents
/// already reached, so only commands that wait for one turn it on.
pub(crate) fn watch_lifecycle(connection: &mut Connection, tab: &Attached) -> Result<()> {
    let on = json!({"enabled": true});
    connection.call("Page.setLifecycleEventsEnabled", on, Some(&tab.session))?;
    Ok(())
}

/// Brings the tab to the front with the keyboard focus, as a person's click on it does, so
/// its page reads `document.hasFocus()` as true. `Target.activateTarget` only switches tabs,
/// and a browser started with DevTools gives its first tab no focus at all.
pub(crate) fn focus(connection: &mut Connection, tab: &Attached) -> Result<()> {
    connection.call("Page.bringToFront", json!({}), Some(&tab.session))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Tab, pick};
    use crate::failure::Code;

    #[test]
    fn tabs_are_picked_by_prefix_then_last_used_then_first() {
        let tabs = ["AB12CD34EF", "AB99", "C0FFEE"].map(|id| Tab {
            id: id.to_owned(),
            url: "about:blank".to_owned(),
            title: String::new(),
            kind: "page".to_owned(),
        });
        assert_eq!(pick(&tabs, Some("c0f"), None).unwrap().id, "C0FFEE");
        assert_eq!(pick(&tabs, None, Some("AB99")).unwrap().id, "AB99");
        assert_eq!(pick(&tabs, None, Some("GONE")).unwrap().id, "AB12CD34EF");
        for wanted in ["AB", "FF"] {
            assert_eq!(
                pick(&tabs, Some(wanted), None).unwrap_err().code,
                Code::NoTab
            );
        }
        assert_eq!(pick(&[], None, None).unwrap_err().code, Code::NoTab);
        assert_eq!(tabs[0].short_id(), "AB12CD34");
    }
}
