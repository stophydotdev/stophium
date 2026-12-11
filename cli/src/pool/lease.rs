//! A job's lease: room in one of the pool's browsers, in a browser context of its own.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};

use super::state::{self, Ended, Slot};
use super::{Shared, by};
use crate::SessionCommand;
use crate::auth::Action;
use crate::batch::Line;
use crate::cdp::{Connection, field};
use crate::commands::{Context, Output};
use crate::cookies;
use crate::failure::{Code, Failure, Result};
use crate::held::{Held, Within};
use crate::network::{NetworkCommand, ReportCommand};
use crate::session::Record;
use crate::tab;

/// The statuses with which a site refuses an identity, as Crawlee counts them.
const BLOCKED: [u64; 3] = [401, 403, 429];

/// One job's room in a [`Pool`](super::Pool): a browser context of its own in one of the
/// pool's browsers, holding its identity's cookies. Dropping it ends the job: the identity
/// keeps the cookies the job left and is scored, and the context closes.
///
/// It keeps one DevTools connection for all its commands, as `batch` does, so it stays on the
/// thread that took it.
pub struct Lease<'pool> {
    shared: &'pool Shared,
    key: String,
    pub(super) slot: Slot,
    pub(super) held: Rc<Held>,
    /// Whether a page it loaded showed a challenge or a blocked status.
    bad: Cell<bool>,
}

impl<'pool> Lease<'pool> {
    /// Opens the job's context in the slot's browser with the identity's cookies, by
    /// [`Options::open_timeout`](super::Options::open_timeout). A browser that fails it
    /// retires.
    pub(super) fn open(shared: &'pool Shared, key: &str, slot: Slot) -> Result<Self> {
        let within = open(shared, &slot).inspect_err(|_| {
            let mut state = shared.state();
            state.leave(key, &slot, true);
            state.trim(shared.options.identities);
            shared.changed.notify_all();
        })?;
        Ok(Self {
            shared,
            key: key.to_owned(),
            slot,
            held: Rc::new(Held::for_job(within)),
            bad: Cell::new(false),
        })
    }

    /// Runs one command in the job's context, as `stophium` runs `argv`: the words after the
    /// binary's name, such as `["open", "https://example.com"]` or `["click", "@e3"]`, with
    /// `--tab` and `--capture` as there. Its [`Output`] holds the text it prints and the JSON
    /// it prints with `--json`. A page that `open`, `back`, `forward` or `reload` ended on
    /// with status 401, 403 or 429, or a bot challenge that did not clear, counts against the
    /// identity.
    ///
    /// The job records its requests and what its pages report from its first command with
    /// `--capture` on, and `network`, `console` and `errors` read only what it recorded.
    ///
    /// # Errors
    ///
    /// The command's failure, as `stophium` reports it. `stophium.connection` once the watch
    /// that guards the job's tabs stopped: its browser takes no more jobs, and the lease should
    /// drop. `stophium.usage` for the commands that reach past the job's own browser context:
    /// `--context`, `context` and `sessions`, which reach other contexts and browsers; `close`,
    /// as the context closes when the lease drops; `set`, `highlight`, `network route` and
    /// `network unroute`, which hold for every tab of the browser; `record` and `trace`, which
    /// run processes beside the browser; and `auth` but `auth login`, which manage the vault
    /// of logins every program of the user shares.
    pub fn run<I>(&self, argv: I) -> Result<Output>
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        let argv: Vec<String> = argv.into_iter().map(Into::into).collect();
        if (self.held.within.as_ref()).is_some_and(|within| !within.jobs.runs()) {
            let message = "the watch that guards the job's tabs stopped: end the job";
            return Err(Failure::new(Code::Connection, message));
        }
        let line = Line::parse(&argv)?;
        let outside = matches!(
            line.command,
            SessionCommand::Context { .. }
                | SessionCommand::Sessions
                | SessionCommand::Close
                | SessionCommand::Set { .. }
                | SessionCommand::Highlight { .. }
                | SessionCommand::Report(ReportCommand::Network(NetworkCommand::Route(_)))
                | SessionCommand::Recording(_)
                | SessionCommand::Auth {
                    action: Action::Save(_)
                        | Action::List
                        | Action::Show { .. }
                        | Action::Delete { .. }
                }
        );
        if outside || line.context.is_some() {
            let message = "a job keeps to its own browser context: `--context`, `context`, \
                `sessions`, `close`, `set`, `highlight`, `network route`, `network unroute`, \
                `record`, `trace` and `auth` but `auth login` are for the command line";
            return Err(Failure::new(Code::Usage, message));
        }
        let navigates = matches!(
            line.command,
            SessionCommand::Open { .. }
                | SessionCommand::Back(_)
                | SessionCommand::Forward(_)
                | SessionCommand::Reload(_)
        );
        let outcome = line.run(&self.context(), Some(Rc::clone(&self.held)));
        let blocked = |output: &Output| {
            let status = output.json.get("status").and_then(Value::as_u64);
            navigates && status.is_some_and(|status| BLOCKED.contains(&status))
        };
        let bad = match &outcome {
            Ok(output) => blocked(output),
            Err(failure) => failure.code == Code::Challenged,
        };
        self.bad.set(self.bad.get() || bad);
        outcome
    }

    /// A command in the job's context, on the lease's connection.
    fn context(&self) -> Context {
        let store = self.shared.store.clone();
        Context {
            within: Some(state::context(self.slot.job)),
            held: Some(Rc::clone(&self.held)),
            ..Context::new(store, state::session(self.slot.browser))
        }
    }
}

/// Ends the job: keeps the cookies it left for its identity and closes its context, on a
/// connection of its own that gives up at [`Options::open_timeout`](super::Options::open_timeout),
/// then scores the identity and frees its room. A browser that could not close the context in
/// time retires. Its browser's watch removes what the job recorded once the context's last tab
/// went.
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let id = (self.held.within.as_ref()).map(|within| within.job.id.clone());
        let (mut cookies, mut closed) = (None, false);
        if let (Ok((_, mut connection)), Some(id)) = (bounded(self.shared, &self.slot), id) {
            cookies = cookies::all(&mut connection, Some(&id)).ok();
            let dispose = json!({"browserContextId": id});
            closed = (connection.call("Target.disposeBrowserContext", dispose, None)).is_ok();
        }
        let ended = Ended {
            slot: &self.slot,
            bad: self.bad.get(),
            lost: !closed,
            cookies,
        };
        let shared = self.shared;
        shared.state().end(&self.key, ended, &shared.options);
        shared.changed.notify_all();
    }
}

/// The record of the browser in `slot`, and a connection to it of its own that gives up once
/// [`Options::open_timeout`](super::Options::open_timeout) passed: its handshake, and every
/// read and write after.
fn bounded(shared: &Shared, slot: &Slot) -> Result<(Record, Connection)> {
    let session = state::session(slot.browser);
    let gone = || {
        let message = format!("session `{session}` is not running");
        Failure::new(Code::NoSession, message)
    };
    let record = shared.store.load(&session)?.ok_or_else(gone)?;
    let connection = Connection::open_by(&record.ws_url, by(shared.options.open_timeout))?;
    Ok((record, connection))
}

/// Opens the browser context of the job in `slot` on a [`bounded`] connection. The job is
/// named to its browser's watch before the context's first tab opens, then the context takes
/// the identity's cookies and a blank tab, and its record is kept for the job's commands.
fn open(shared: &Shared, slot: &Slot) -> Result<Within> {
    let (record, mut connection) = bounded(shared, slot)?;
    let params = json!({"disposeOnDetach": false});
    let created = connection.call("Target.createBrowserContext", params, None)?;
    let id = field(&created, "/browserContextId", "Target.createBrowserContext")?;
    let session = state::session(slot.browser);
    let within = Within {
        folder: shared.store.folder(&session)?.join(&id),
        job: slot.jobs.job(&id),
        jobs: Arc::clone(&slot.jobs),
    };
    if !slot.cookies.is_empty() {
        cookies::put(&mut connection, Some(&id), &slot.cookies)?;
    }
    let blank = tab::create(&mut connection, "about:blank", Some(&id), false)?;
    let context = Context {
        within: Some(state::context(slot.job)),
        ..Context::new(shared.store.clone(), session)
    };
    context.save(&Record {
        tab: Some(blank.id),
        context_id: Some(id),
        ..record
    })?;
    Ok(within)
}
