//! The session commands: each connects to its session's browser, acts and returns what to print.

#[cfg(test)]
mod tests;

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};
use crate::launch::Options;
use crate::page;
use crate::session::{Record, Store};
use crate::tab::{self, Attached, Tab};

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

/// Which session and tab a command works on.
pub(crate) struct Context {
    pub(crate) store: Store,
    pub(crate) session: String,
    pub(crate) tab: Option<String>,
}

impl Context {
    /// A command on `session`, with nothing else chosen: the session's last tab.
    pub(crate) fn new(store: Store, session: impl Into<String>) -> Self {
        Self {
            store,
            session: session.into(),
            tab: None,
        }
    }

    /// The session's running browser and record.
    pub(crate) fn browser(&self) -> Result<Option<(Record, Connection)>> {
        self.store.running(&self.session)
    }

    pub(crate) fn save(&self, record: &Record) -> Result<()> {
        self.store.save(&self.session, record)
    }

    /// Saves the tab `id` as the one later commands use when they name none.
    pub(crate) fn keep(&self, record: &mut Record, id: &str) -> Result<()> {
        record.tab = Some(id.to_owned());
        self.save(record)
    }
}

/// Opens `url` in the session's tab, starting the session's browser first when it is not
/// running.
pub(crate) fn open(context: &Context, url: &str, options: &Options) -> Result<Output> {
    let started = context.browser()?.is_none();
    if started {
        context.store.open(&context.session, options)?;
    }
    let go = |connection: &mut Connection, tab: &Attached| {
        tab::focus(connection, tab)?;
        page::goto(connection, tab, url)
    };
    let mut output = land(context, go)?;
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("started".to_owned(), started.into());
    }
    Ok(output)
}

/// Loads a page in the command's tab with `go` and describes the tab.
fn land(
    context: &Context,
    go: impl FnOnce(&mut Connection, &Attached) -> Result<Option<Value>>,
) -> Result<Output> {
    let (mut record, mut connection, chosen, attached) = current_attached(context)?;
    tab::enable(&mut connection, &attached)?;
    go(&mut connection, &attached)?;
    remember(context, &mut record, &mut connection, &chosen.id)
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
    let tabs = tab::list(&mut connection)?;
    let chosen = tab::pick(&tabs, context.tab.as_deref(), record.tab.as_deref())?;
    Ok((record, connection, chosen))
}

/// [`current`], with a DevTools session on the tab.
pub(crate) fn current_attached(context: &Context) -> Result<(Record, Connection, Tab, Attached)> {
    let (record, mut connection, chosen) = current(context)?;
    let session = connection.attach(&chosen.id)?;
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
    let tabs = tab::list(connection)?;
    let now = tabs.into_iter().find(|tab| tab.id == id);
    let now = now.ok_or_else(|| Failure::maybe_ran(Code::NoTab, "the tab closed"))?;
    let text = format!("{}  {}  {}", now.short_id(), now.title, now.url);
    Ok(Output::new(text, now.json()))
}
