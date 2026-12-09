//! Tabs: listing them, picking one by a short id, and attaching to it.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::cdp::{Connection, field};
use crate::failure::{Code, Failure, Result};
use crate::poll;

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

/// The open tabs in the browser context `id`, or in every context for `None`, in Chromium's
/// order.
pub(crate) fn list(connection: &mut Connection, id: Option<&str>) -> Result<Vec<Tab>> {
    #[derive(Deserialize)]
    struct Targets {
        #[serde(rename = "targetInfos")]
        tabs: Vec<Tab>,
    }
    let mut tabs = connection
        .call_as::<Targets>("Target.getTargets", json!({}), None)?
        .tabs;
    tabs.retain(|tab| tab.kind == "page" && (id.is_none() || tab.context.as_deref() == id));
    Ok(tabs)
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

/// A session on the tab, with page events turned on.
pub(crate) fn attach(connection: &mut Connection, tab: &Tab) -> Result<Attached> {
    let attached = attach_sending(connection, tab)?;
    let session = Some(attached.session.as_str());
    connection.call("Page.enable", json!({}), session)?;
    Ok(attached)
}

/// [`attach`], without waiting for `Page.enable` to answer, for a command that waits for no
/// page event the tab's renderer sends: a session runs its commands in order, and a tab that
/// cannot take it fails the command's next call instead. A navigation the browser starts can
/// move the tab to a new renderer before the old one has turned page events on, which then
/// stay off, so commands that navigate use [`attach`].
pub(crate) fn attach_sending(connection: &mut Connection, tab: &Tab) -> Result<Attached> {
    let session = connection.attach(&tab.id)?;
    connection.send("Page.enable", json!({}), Some(&session))?;
    let id = tab.id.clone();
    Ok(Attached { session, id })
}

/// Turns on `Page.lifecycleEvent`. Chromium first repeats the states the tab's documents
/// already reached, so only commands that wait for one turn it on.
pub(crate) fn watch_lifecycle(connection: &mut Connection, tab: &Attached) -> Result<()> {
    let on = json!({"enabled": true});
    connection.call("Page.setLifecycleEventsEnabled", on, Some(&tab.session))?;
    Ok(())
}

/// Opens a tab in the browser context `within`, or in the default one for `None`, in a
/// window of its own when `window`. Chromium reads `newWindow: false` as a tab in a window the
/// context has, which a new context lacks, so it goes only when true.
pub(crate) fn create(
    connection: &mut Connection,
    url: &str,
    within: Option<&str>,
    window: bool,
) -> Result<Tab> {
    let mut params = json!({"url": url});
    if let Some(fields) = params.as_object_mut() {
        fields.extend(within.map(|context| ("browserContextId".to_owned(), context.into())));
        fields.extend(window.then(|| ("newWindow".to_owned(), true.into())));
    }
    let created = connection.call("Target.createTarget", params, None)?;
    let id = field(&created, "/targetId", "Target.createTarget")?;
    let tab = list(connection, None)?.into_iter().find(|tab| tab.id == id);
    tab.ok_or_else(|| Failure::maybe_ran(Code::NoTab, "the new tab closed at once"))
}

/// Closes the tab and returns once Chromium no longer lists it: `Target.closeTarget` answers
/// before the tab is gone.
pub(crate) fn close(connection: &mut Connection, tab: &Tab) -> Result<()> {
    connection.call("Target.closeTarget", json!({"targetId": tab.id}), None)?;
    let what = format!("close tab {}", tab.short_id());
    let every = Duration::from_millis(20);
    poll::wait(Duration::from_secs(5), every, &what, || {
        let open = list(connection, None)?.iter().any(|open| open.id == tab.id);
        Ok((!open).then_some(()))
    })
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
            context: None,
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
