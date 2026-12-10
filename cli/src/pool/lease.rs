//! A job's lease: room in one of the pool's browsers, in a browser context of its own.

use std::cell::Cell;
use std::mem;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use super::Pool;
use super::state::{self, Ended, Slot};
use crate::SessionCommand;
use crate::batch::Line;
use crate::commands::{self, Context, Output};
use crate::contexts::{self, ContextAction};
use crate::cookies::{self, Cookie};
use crate::failure::{Code, Failure, Result};
use crate::held::Held;
use crate::session::Store;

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
    held: Rc<Held>,
    /// Whether a page it loaded showed a challenge or a blocked status.
    bad: Cell<bool>,
    /// Whether its browser went away.
    lost: Cell<bool>,
}

impl<'pool> Lease<'pool> {
    /// Opens the job's context in the slot's browser with the identity's cookies, within the
    /// pool's time. A browser that fails it retires.
    pub(super) fn open(pool: &'pool Pool, key: &str, slot: Slot) -> Result<Self> {
        let (store, session) = (pool.shared.store.clone(), state::session(slot.browser));
        let (name, cookies) = (state::context(slot.job), slot.cookies.clone());
        let limit = pool.options.open_timeout;
        let opened = timed(limit, move || open_context(store, session, name, &cookies));
        if let Err(failure) = opened {
            pool.shared.state().leave(slot.browser, true);
            pool.shared.changed.notify_all();
            return Err(failure);
        }
        Ok(Self {
            pool,
            key: key.to_owned(),
            slot,
            held: Rc::default(),
            bad: Cell::new(false),
            lost: Cell::new(false),
        })
    }

    /// Runs one command in the job's context, as `stophium` runs `argv`: the words after the
    /// binary's name, such as `["open", "https://example.com"]` or `["click", "@e3"]`, with
    /// `--tab` and `--capture` as there. Its [`Output`] holds the text it prints and the JSON
    /// it prints with `--json`. A page that showed a bot challenge or a blocked status counts
    /// against the identity.
    ///
    /// # Errors
    ///
    /// The command's failure, as `stophium` reports it; `stophium.usage` for `--context`,
    /// `context`, `record` and `trace`, as a job keeps to its own context and process.
    pub fn run<I>(&self, argv: I) -> Result<Output>
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        let argv: Vec<String> = argv.into_iter().map(Into::into).collect();
        let line = Line::parse(&argv)?;
        let outside = matches!(
            line.command,
            SessionCommand::Context { .. } | SessionCommand::Recording(_)
        );
        if outside || line.context.is_some() {
            let message = "a job keeps to its own context and process: `--context`, `context`, \
                `record` and `trace` are for the command line";
            return Err(Failure::new(Code::Usage, message));
        }
        let outcome = line.run(&self.context(), Some(Rc::clone(&self.held)));
        let status = |output: &Output| output.json.get("status").and_then(Value::as_u64);
        let (bad, lost) = match &outcome {
            Ok(output) => (
                status(output).is_some_and(|status| BLOCKED.contains(&status)),
                false,
            ),
            Err(failure) => (
                failure.code == Code::Challenged,
                matches!(failure.code, Code::Connection | Code::NoSession),
            ),
        };
        self.bad.set(self.bad.get() || bad);
        self.lost.set(self.lost.get() || lost);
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

/// Ends the job: keeps the cookies it left for its identity, closes its context, then scores
/// the identity and frees its room.
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let context = self.context();
        let alive = !self.lost.get() && matches!(context.session_browser(), Ok(Some(_)));
        let cookies = alive.then(|| {
            let (record, mut connection) = context.browser().ok().flatten()?;
            cookies::all(&mut connection, record.context_id.as_deref()).ok()
        });
        if alive {
            contexts::close(&context, &state::context(self.slot.job)).ok();
        }
        drop(context);
        drop(mem::take(&mut self.held));
        let ended = Ended {
            slot: &self.slot,
            bad: self.bad.get(),
            lost: !alive,
            cookies: cookies.flatten(),
        };
        let pool = self.pool;
        pool.shared.state().end(&self.key, ended, &pool.options);
        pool.shared.changed.notify_all();
    }
}

/// Opens the context `name` in the browser of `session`, holding `cookies`.
fn open_context(store: Store, session: String, name: String, cookies: &[Cookie]) -> Result<()> {
    let context = Context::new(store, session);
    let proxy = None;
    contexts::run(
        &context,
        ContextAction::New {
            name: name.clone(),
            proxy,
        },
    )?;
    if cookies.is_empty() {
        return Ok(());
    }
    let within = Context {
        within: Some(name),
        ..context
    };
    let (record, mut connection) = commands::running(&within)?;
    cookies::put(&mut connection, record.context_id.as_deref(), cookies)
}

/// Runs `work` on a thread of its own and waits `limit` for it. Work that takes longer goes on
/// unwaited, as it ends once its browser closes.
fn timed(limit: Duration, work: impl FnOnce() -> Result<()> + Send + 'static) -> Result<()> {
    let (done, finished) = mpsc::channel();
    thread::spawn(move || done.send(work()));
    finished.recv_timeout(limit).unwrap_or_else(|_| {
        let message = format!("opening the job's browser context took longer than {limit:?}");
        Err(Failure::maybe_ran(Code::Timeout, message))
    })
}
