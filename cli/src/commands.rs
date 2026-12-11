//! The session commands: each connects to its session's browser, acts and returns what to print.

mod tabs;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::challenge::Cleared;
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
pub struct Output {
    /// What the command prints.
    pub text: String,
    /// What the command prints with `--json`.
    pub json: Value,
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
            None => dialog::running(&self.store, &self.session),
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
/// to clear by itself, and describes the tab with the address of the document its main frame
/// shows and that document's HTTP status: the one its loader got, whatever address script
/// moved it to since.
fn land(
    context: &Context,
    wait: Duration,
    go: impl FnOnce(&mut Connection, &Attached) -> Result<Option<Value>>,
) -> Result<Output> {
    let (mut record, mut connection, chosen, attached) = current_attached(context)?;
    tab::enable(&mut connection, &attached)?;
    let first = go(&mut connection, &attached)?;
    let landed = challenge::landed(&mut connection, &attached, first.as_ref(), wait);
    let cleared = landed.as_ref().ok().and_then(Option::as_ref);
    let mut documents: Vec<Value> = first.into_iter().collect();
    documents.extend(cleared.and_then(Cleared::document));
    let shown = page::shown(&mut connection, &attached);
    documents.extend(page::documents(&mut connection, &attached));
    page::quiet(&mut connection, &attached)?;
    let mut output = remember(context, &mut record, &mut connection, &chosen.id)?;
    if let Some((url, loader)) = shown {
        let loaded = |document: &&Value| document.get("loaderId") == Some(&loader);
        let document = documents.iter().rev().find(loaded);
        let status = document.and_then(|document| document.pointer("/response/status"));
        output = showing(output, url, status.cloned());
    }
    challenge::mention(output, landed)
}

/// `output`, which describes a tab, with `url` for the tab's address and the `status` of the
/// document there.
fn showing(mut output: Output, url: String, status: Option<Value>) -> Output {
    let listed = output.json.get("url").and_then(Value::as_str);
    let text =
        listed.and_then(|listed| Some(format!("{}{url}", output.text.strip_suffix(listed)?)));
    output.text = text.unwrap_or(output.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("url".to_owned(), url.into());
        fields.extend(status.map(|status| ("status".to_owned(), status)));
    }
    output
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
    let (mut record, mut connection, chosen, attached) = current_attached(context)?;
    tab::enable(&mut connection, &attached)?;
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

/// The sessions whose browser runs. One that runs but does not answer, as when it is paused,
/// is listed too, marked in the text.
pub(crate) fn sessions(store: &Store) -> Result<Output> {
    let (mut running, mut lines) = (Vec::new(), Vec::new());
    for name in store.names()? {
        let line = match store.running(&name) {
            Ok(None) => continue,
            Ok(Some(_)) => name.clone(),
            Err(failure) => format!("{name} (not answering: {})", failure.message),
        };
        running.push(name);
        lines.push(line);
    }
    Ok(Output::new(lines.join("\n"), json!(running)))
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
    let chosen = pick(context, &record, &mut connection)?;
    Ok((record, connection, chosen))
}

/// The tab this command works on among the tabs of `record`'s browser context, which the
/// dialog guard's plan answers from now on.
pub(crate) fn pick(context: &Context, record: &Record, connection: &mut Connection) -> Result<Tab> {
    let tabs = tab::list(connection, record.context_id.as_deref())?;
    let chosen = tab::pick(&tabs, context.tab.as_deref(), record.tab.as_deref())?;
    dialog::act_on(context, &chosen.id);
    Ok(chosen)
}

/// [`current`], with a DevTools session on the tab. A command that names no tab asks for a
/// session on the session's last tab while it lists the tabs, as that tab is the one picked
/// while it is open.
pub(crate) fn current_attached(context: &Context) -> Result<(Record, Connection, Tab, Attached)> {
    let (record, mut connection) = running(context)?;
    let last = record.tab.as_deref().filter(|_| context.tab.is_none());
    let within = record.context_id.as_deref();
    let (tabs, early) = tab::list_attaching(&mut connection, within, last)?;
    let chosen = tab::pick(&tabs, context.tab.as_deref(), record.tab.as_deref())?;
    dialog::act_on(context, &chosen.id);
    let session = match early.filter(|_| Some(chosen.id.as_str()) == last) {
        Some(session) => session,
        None => connection.attach(&chosen.id)?,
    };
    let id = chosen.id.clone();
    Ok((record, connection, chosen, Attached { session, id }))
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
