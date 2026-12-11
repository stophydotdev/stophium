//! A job's lease: room in one of the pool's browsers, in a browser context of its own.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::Value;

use super::state::{self, Ended, Slot};
use super::{Pool, by};
use crate::SessionCommand;
use crate::auth::Action;
use crate::batch::Line;
use crate::cdp::{Connection, field};
use crate::commands::{self, Context, Output};
use crate::contexts::{self, ContextAction};
use crate::cookies;
use crate::failure::{Code, Failure, Result};
use crate::held::{Held, Within};
use crate::network::{NetworkCommand, ReportCommand};

/// The statuses with which a site refuses an identity, as Crawlee counts them.
const BLOCKED: [u64; 3] = [401, 403, 429];

/// One job's room in a [`Pool`]: a browser context of its own in one of the pool's browsers,
/// holding its identity's cookies. Dropping it ends the job: the identity keeps the cookies the
/// job left and is scored, and the context closes.
///
/// It keeps one DevTools connection for all its commands, as `batch` does, so it stays on the
/// thread that took it.
pub struct Lease<'pool> {
    pool: &'pool Pool,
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
    pub(super) fn open(pool: &'pool Pool, key: &str, slot: Slot) -> Result<Self> {
        let opened = bounded(pool, &slot).and_then(|context| open_context(&context, &slot));
        let folder = pool.shared.store.folder(&state::session(slot.browser));
        let within = opened.and_then(|id| {
            Ok(Within {
                folder: folder?.join(&id),
                job: slot.jobs.job(&id),
                jobs: Arc::clone(&slot.jobs),
            })
        });
        let within = within.inspect_err(|_| {
            let mut state = pool.shared.state();
            state.leave(key, &slot, true);
            state.trim(pool.options.identities);
            pool.shared.changed.notify_all();
        })?;
        Ok(Self {
            pool,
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
        let store = self.pool.shared.store.clone();
        Context {
            within: Some(state::context(self.slot.job)),
            held: Some(Rc::clone(&self.held)),
            ..Context::new(store, state::session(self.slot.browser))
        }
    }
}

/// Ends the job: keeps the cookies it left for its identity and closes its context, by
/// [`Options::open_timeout`](super::Options::open_timeout), then scores the identity and frees
/// its room. A browser that could not close the context in time retires. Its browser's watch
/// removes what the job recorded once the context's last tab went.
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let context = bounded(self.pool, &self.slot);
        let cookies = context.as_ref().ok().and_then(|context| {
            let (record, mut connection) = commands::running(context).ok()?;
            cookies::all(&mut connection, record.context_id.as_deref()).ok()
        });
        let name = state::context(self.slot.job);
        let closed = context.and_then(|context| contexts::close(&context, &name));
        if let Some(within) = &self.held.within {
            within.jobs.forget(&within.job.id);
        }
        let ended = Ended {
            slot: &self.slot,
            bad: self.bad.get(),
            lost: closed.is_err(),
            cookies,
        };
        let pool = self.pool;
        pool.shared.state().end(&self.key, ended, &pool.options);
        pool.shared.changed.notify_all();
    }
}

/// A command in the browser context of the job in `slot`, on a connection of its own that
/// gives up once [`Options::open_timeout`](super::Options::open_timeout) passed.
fn bounded(pool: &Pool, slot: &Slot) -> Result<Context> {
    let session = state::session(slot.browser);
    let record = pool.shared.store.load(&session)?;
    let gone = || {
        Failure::new(
            Code::NoSession,
            format!("session `{session}` is not running"),
        )
    };
    let record = record.ok_or_else(gone)?;
    let connection = Connection::open_by(&record.ws_url, by(pool.options.open_timeout))?;
    Ok(Context {
        within: Some(state::context(slot.job)),
        held: Some(Rc::new(Held::on(record.ws_url, connection))),
        ..Context::new(pool.shared.store.clone(), session)
    })
}

/// Opens the browser context of the job in `slot`, holding its identity's cookies, and
/// returns its id.
fn open_context(context: &Context, slot: &Slot) -> Result<String> {
    let new = ContextAction::New {
        name: state::context(slot.job),
        proxy: None,
    };
    let opened = contexts::run(context, new)?;
    let id = field(&opened.json, "/id", "context new")?;
    if !slot.cookies.is_empty() {
        let (record, mut connection) = commands::running(context)?;
        cookies::put(&mut connection, record.context_id.as_deref(), &slot.cookies)?;
    }
    Ok(id)
}
