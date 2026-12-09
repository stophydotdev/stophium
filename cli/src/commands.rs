//! The session commands: each connects to its session's browser, acts and returns what to print.

mod tabs;

use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};
use crate::held::Held;
use crate::launch::Options;
use crate::limit::Budget;
use crate::session::{Record, Store};
use crate::tab::{self, Attached, Tab};
use crate::{challenge, contexts, dialog, network, overrides, page};
pub(crate) use tabs::{close_tab, new_tab, select_tab, tabs};

/// What a command prints: text for people and agents, JSON with `--json`.
#[derive(Debug)]
pub(crate) struct Output {
    pub(crate) text: String,
    pub(crate) json: Value,
}

impl Output {
    pub(crate) fn new(text: impl Into<String>, json: Value) -> Self {
        let text = text.into();
        Self { text, json }
    }
}

/// Which session, browser context and tab a command works on.
pub(crate) struct Context {
    pub(crate) store: Store,
    pub(crate) session: String,
    /// The `stophium context` a command works in; `None` for the session's default one.
    pub(crate) within: Option<String>,
    pub(crate) tab: Option<String>,
    /// What a long-lived `batch` or `mcp` keeps for all its commands; `None` for one command.
    pub(crate) held: Option<Rc<Held>>,
    /// The `--capture` patterns of a command that acts on the page.
    pub(crate) capture: Vec<String>,
    /// What this command spent against the session's `--limit`.
    pub(crate) budget: Rc<Budget>,
}

impl Context {
    /// A command on `session`, with nothing else chosen: the session's own browser context and
    /// last tab, no capture, a budget of its own and nothing held from an earlier command.
    pub(crate) fn new(store: Store, session: impl Into<String>) -> Self {
        Self {
            store,
            session: session.into(),
            within: None,
            tab: None,
            held: None,
            capture: Vec::new(),
            budget: Rc::default(),
        }
    }

    /// The session's running browser, with the record of the context the command works in,
    /// spending this command's budget.
    pub(crate) fn browser(&self) -> Result<Option<(Record, Connection)>> {
        let Some((session, mut connection)) = self.session_browser()? else {
            return Ok(None);
        };
        self.budget.begin(&session);
        connection.spend(Rc::clone(&self.budget));
        let record = match &self.within {
            Some(name) => contexts::find(self, name, &session)?,
            None => session,
        };
        Ok(Some((record, connection)))
    }

    /// The session's running browser and record, through the connection [`Held`] kept when
    /// there is one, once the watches the command runs beside are ready.
    pub(crate) fn session_browser(&self) -> Result<Option<(Record, Connection)>> {
        let running = match &self.held {
            Some(held) => held.running(&self.store, &self.session),
            None => self.store.running(&self.session),
        };
        crate::watch::ready();
        running
    }
}

/// Where a tab command moves the tab.
#[derive(Clone, Copy)]
pub(crate) enum Move {
    Back,
    Forward,
    Reload,
}

/// Opens `url` in the session's tab, starting the session's browser first when it is not
/// running, and waits up to `wait` for a bot challenge on the page to clear by itself. The
/// dialog guard and the network recorder can only attach once the browser runs, so `open`
/// places its own, after the start and before the page loads.
pub(crate) fn open(
    context: &Context,
    url: &str,
    options: &Options,
    wait: Duration,
) -> Result<Output> {
    let fresh = match context.browser()? {
        Some(_) => None,
        None => Some(context.store.open(&context.session, options)?.0),
    };
    let go = |connection: &mut Connection, tab: &Attached| {
        tab::focus(connection, tab)?;
        page::goto(connection, tab, url)
    };
    let load = || land(context, wait, go);
    let load = || overrides::applied(context, || network::recorded(context, load));
    let mut output = dialog::guarded(context, load)?;
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("started".to_owned(), fresh.is_some().into());
    }
    if let Some(record) = fresh.filter(|_| options.shared_cache.is_some()) {
        crate::launch::mention_cache(&mut output, record.shared_cache.is_some());
    }
    Ok(output)
}

/// Moves the tab through its history or reloads it, then waits up to `wait` for a bot
/// challenge on the page to clear by itself.
pub(crate) fn travel(context: &Context, way: Move, wait: Duration) -> Result<Output> {
    land(context, wait, |connection, tab| match way {
        Move::Back => page::history(connection, tab, -1),
        Move::Forward => page::history(connection, tab, 1),
        Move::Reload => page::reload(connection, tab),
    })
}

/// Loads a page in the command's tab with `go`, waits up to `wait` for a bot challenge on it
/// to clear by itself, and describes the tab.
fn land(
    context: &Context,
    wait: Duration,
    go: impl FnOnce(&mut Connection, &Attached) -> Result<Option<Value>>,
) -> Result<Output> {
    let (mut record, mut connection, chosen) = current(context)?;
    let attached = tab::attach(&mut connection, &chosen)?;
    let response = go(&mut connection, &attached)?;
    let landed = challenge::landed(&mut connection, &attached, response, wait);
    let output = remember(context, &mut record, &mut connection, &chosen.id)?;
    challenge::mention(output, landed)
}

/// The tab's address or title, read from Chromium's tab list without touching the page.
pub(crate) fn get(context: &Context, title: bool) -> Result<Output> {
    let (mut record, _, chosen) = current(context)?;
    let value = if title { &chosen.title } else { &chosen.url };
    context.keep(&mut record, &chosen.id)?;
    Ok(Output::new(
        value,
        json!({"tab": chosen.short_id(), "value": value}),
    ))
}

pub(crate) fn screenshot(context: &Context, path: &Path, full: bool) -> Result<Output> {
    let (mut record, mut connection, chosen) = current(context)?;
    let attached = tab::attach(&mut connection, &chosen)?;
    let (png, _) = page::screenshot(&mut connection, &attached, full)?;
    fs::write(path, &png).map_err(|error| Failure::io(path, error))?;
    context.keep(&mut record, &chosen.id)?;
    let (tab, bytes) = (chosen.short_id(), png.len());
    let text = format!("{} ({bytes} bytes)", path.display());
    let json = json!({"tab": tab, "path": path, "bytes": bytes});
    Ok(Output::new(text, json))
}

pub(crate) fn close(context: &Context) -> Result<Output> {
    let session = &context.session;
    let closed = context.store.close(session)?;
    let text = if closed {
        format!("closed session `{session}`")
    } else {
        format!("session `{session}` was not running")
    };
    let json = json!({"session": session, "closed": closed});
    Ok(Output::new(text, json))
}

pub(crate) fn sessions(store: &Store) -> Result<Output> {
    let mut running = Vec::new();
    for name in store.names()? {
        if store.running(&name)?.is_some() {
            running.push(name);
        }
    }
    Ok(Output::new(running.join("\n"), json!(running)))
}

/// The session's running browser, or `no_session`.
pub(crate) fn running(context: &Context) -> Result<(Record, Connection)> {
    let session = &context.session;
    let message = || format!("session `{session}` is not running");
    let running = context.browser()?;
    running.ok_or_else(|| Failure::new(Code::NoSession, message()))
}

/// The session's browser and the tab this command works on.
pub(crate) fn current(context: &Context) -> Result<(Record, Connection, Tab)> {
    let (record, mut connection) = running(context)?;
    let tabs = tab::list(&mut connection, record.context_id.as_deref())?;
    let chosen = tab::pick(&tabs, context.tab.as_deref(), record.tab.as_deref())?;
    Ok((record, connection, chosen))
}

/// Saves `id` as the session's tab and describes it as it is now.
pub(crate) fn remember(
    context: &Context,
    record: &mut Record,
    connection: &mut Connection,
    id: &str,
) -> Result<Output> {
    context.keep(record, id)?;
    let tabs = tab::list(connection, None)?;
    let now = tabs.into_iter().find(|tab| tab.id == id);
    let now = now.ok_or_else(|| Failure::maybe_ran(Code::NoTab, "the tab closed"))?;
    let text = format!("{}  {}  {}", now.short_id(), now.title, now.url);
    Ok(Output::new(text, now.json()))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Move, close, close_tab, get, new_tab, open, screenshot, tabs, travel};
    use crate::failure::Code;
    use crate::testing::{Session, options};

    #[test]
    fn a_session_outlives_each_command_until_it_is_closed() {
        let session = Session::new();
        let context = &session.context;
        let one = "data:text/html,<title>one</title>";
        let two = "data:text/html,<title>two</title><p style='height:3000px'>tall</p>";

        let first = open(context, one, &options(), Duration::ZERO).unwrap();
        assert_eq!(first.json["started"], true);
        let again = open(context, two, &options(), Duration::ZERO).unwrap();
        assert_eq!(again.json["started"], false);
        assert_eq!(again.json["tab"], first.json["tab"]);
        let back = travel(context, Move::Back, Duration::ZERO).unwrap();
        assert_eq!(back.json["title"], "one");
        let forward = travel(context, Move::Forward, Duration::ZERO).unwrap();
        assert_eq!(forward.json["title"], "two");
        assert_eq!(get(context, true).unwrap().text, "two");

        let shot = session.dir.join("full.png");
        screenshot(context, &shot, true).unwrap();
        let png = std::fs::read(&shot).unwrap();
        let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
        assert!(height >= 3000, "full page is {height}px tall");

        let added = new_tab(context, Some(one), false).unwrap().json;
        let listed = tabs(context).unwrap().json;
        let listed = listed.as_array().unwrap();
        let selected = listed.iter().find(|tab| tab["selected"] == true).unwrap();
        assert_eq!((listed.len(), &selected["tab"]), (2, &added["tab"]));
        close_tab(context).unwrap();
        assert_eq!(get(context, true).unwrap().text, "two");
        let (_, mut connection, before) = super::current(context).unwrap();
        let window = new_tab(context, Some(one), true).unwrap().json;
        let (_, _, opened) = super::current(context).unwrap();
        let windows = [before, opened].map(|tab| {
            let target = serde_json::json!({"targetId": tab.id});
            connection
                .call("Browser.getWindowForTarget", target, None)
                .unwrap()["windowId"]
                .clone()
        });
        assert_ne!(windows[0], windows[1], "a window of its own");
        assert_eq!(window["title"], "one");
        close_tab(context).unwrap();

        let profile = context.store.load("test").unwrap().unwrap().profile;
        assert_eq!(close(context).unwrap().json["closed"], true);
        assert!(!profile.exists(), "the session's own profile is removed");
        assert_eq!(get(context, false).unwrap_err().code, Code::NoSession);
    }
}
