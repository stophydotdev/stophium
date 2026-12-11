//! A pool of browsers for a program that runs many jobs at once, after Crawlee's `BrowserPool`
//! and `SessionPool`. Each browser is a session in the pool's own store and each job a browser
//! context in one, so a job runs the commands an agent runs, through the runner `batch` uses.
//!
//! A job names an identity. Its device and proxy exit are its browser's, and its cookies go
//! from job to job, so its jobs run one at a time in browsers that show its device and exit:
//! the browser it first landed in, or a new one started like it. An identity that gets blocked
//! too often, or is used too often, retires with the browsers that show it; the next job under
//! its name gets a new browser's device and exit and no cookies.
//!
//! Each browser keeps a profile of its own, made as it starts and removed as it closes, and a
//! job's browser context keeps nothing on disk: its cookies go to its identity as the job
//! ends. So the reaper stops a browser with signals, and nothing a job left is lost.

mod lease;
mod options;
mod reaper;
mod router;
mod start;
mod state;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use clap::Parser;

use crate::allow::Allow;
use crate::block;
use crate::failure::{Code, Failure, Result};
use crate::identity::random_seed;
use crate::launch::Launch;
use crate::proxy::{Served, Upstream};
use crate::session::Store;
pub use lease::Lease;
pub use options::Options;
use reaper::reap;
pub(crate) use router::{Job, Jobs};
use state::{Next, State};

/// How often a job that waits for room checks the machine's load again, as Crawlee does.
const POLL: Duration = Duration::from_millis(500);
/// A wait longer than any clock here counts: 136 years.
const NEVER: Duration = Duration::from_secs(1 << 32);

/// The flags every browser of a pool starts with.
#[derive(Parser)]
#[command(name = "pool", no_binary_name = true)]
struct PoolFlags {
    #[command(flatten)]
    launch: Launch,
    #[command(flatten)]
    allow: Allow,
}

/// Browsers for many jobs at once, each job in a browser context of its own. It is `Sync`:
/// share it between threads, and take a [`Lease`] on the thread that runs the job.
pub struct Pool {
    shared: Arc<Shared>,
    reaper: Option<JoinHandle<()>>,
}

/// What the pool shares with the threads that start and close its browsers.
struct Shared {
    store: Store,
    dir: PathBuf,
    state: Mutex<State>,
    /// Told whenever a browser or a job comes or goes.
    changed: Condvar,
    options: Options,
    flags: PoolFlags,
    /// The `--block` engine every browser loads, compiled as the pool starts and kept in its
    /// folder.
    block: Option<PathBuf>,
    /// Each proxy with a login, and the relay that serves it until the pool drops.
    relays: Mutex<Vec<(Upstream, Served)>>,
}

/// The pool's state, locked.
type Guard<'a> = MutexGuard<'a, State>;

impl Shared {
    fn state(&self) -> Guard<'_> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The failure of a job that found no room within [`Options::wait_timeout`].
    fn no_room(&self) -> Failure {
        let waited = self.options.wait_timeout;
        Failure::new(
            Code::Timeout,
            format!("no browser had room for the job within {waited:?}"),
        )
    }

    /// `state`, unless the job's `deadline` for room has passed, even when room came with it.
    fn within<'a>(&self, state: Guard<'a>, deadline: Instant) -> Result<Guard<'a>> {
        if Instant::now() >= deadline {
            return Err(self.no_room());
        }
        Ok(state)
    }

    /// Waits to be told of a change, for `limit` at most when there is one.
    fn wait<'a>(&self, state: Guard<'a>, limit: Option<Duration>) -> Guard<'a> {
        let Some(limit) = limit else {
            return (self.changed.wait(state)).unwrap_or_else(PoisonError::into_inner);
        };
        let waited = self.changed.wait_timeout(state, limit);
        waited.unwrap_or_else(PoisonError::into_inner).0
    }
}

impl Pool {
    /// A pool with no browser open yet: the first job starts one. The filter lists `--block`
    /// needs are downloaded and compiled now, so no launch waits for them.
    ///
    /// # Errors
    ///
    /// `stophium.usage` when `options.flags` are not flags `stophium mcp` takes or hold
    /// `--user-data-dir`, and the failure to get the filter lists `--block` needs.
    pub fn new(options: Options) -> Result<Self> {
        let flags = PoolFlags::try_parse_from(&options.flags).map_err(|error| {
            let message = error.render().to_string();
            Failure::new(Code::Usage, format!("pool flags: {}", message.trim_end()))
        })?;
        if flags.launch.user_data_dir.is_some() {
            let message = "pool flags: --user-data-dir: each browser keeps a profile of its own";
            return Err(Failure::new(Code::Usage, message));
        }
        let dir = std::env::temp_dir().join(format!("stophium-pool-{:016x}", random_seed()));
        let block = block::engine(&flags.launch.block)?;
        let block = block.map(|engine| keep(&engine, &dir)).transpose()?;
        let shared = Arc::new(Shared {
            store: Store::pooled(dir.join("sessions")),
            dir,
            state: Mutex::default(),
            changed: Condvar::new(),
            options,
            flags,
            block,
            relays: Mutex::default(),
        });
        let reaping = Arc::clone(&shared);
        let reaper = Some(thread::spawn(move || reap(&reaping)));
        Ok(Self { shared, reaper })
    }

    /// Takes room for one job of the identity `key` once its last job ended, in a browser with
    /// room, starting one while there are fewer than [`Options::browsers`] and the machine has
    /// room, else waiting for a job to end. The job ends when the lease drops.
    ///
    /// # Errors
    ///
    /// `stophium.timeout` once it waited [`Options::wait_timeout`], `stophium.launch` when a
    /// browser does not start in time, and the failure of the context it could not open.
    pub fn lease(&self, key: &str) -> Result<Lease<'_>> {
        let shared = &self.shared;
        let deadline = by(shared.options.wait_timeout);
        let mut state = shared.state();
        let slot = loop {
            state = match state.next(key, &shared.options) {
                Next::Run(slot) => break slot,
                Next::Start => start::start(shared, state, key, deadline)?,
                Next::Wait(retired) => self.wait(state, deadline, retired)?,
            };
        };
        drop(state);
        Lease::open(shared, key, slot)
    }

    /// Waits for a job to end or a browser to close, first waking the reaper when it `retired`
    /// one; fails once `deadline` has passed, even when room came with it.
    fn wait<'a>(&'a self, state: Guard<'a>, deadline: Instant, retired: bool) -> Result<Guard<'a>> {
        if retired {
            self.shared.changed.notify_all();
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let state = self.shared.wait(state, Some(left.min(POLL)));
        self.shared.within(state, deadline)
    }

    /// How many browsers are open, counting retired ones that still run jobs.
    #[must_use]
    pub fn browsers(&self) -> usize {
        self.shared.state().browsers.len()
    }
}

/// When `limit` from now ends, or never for a limit past what a clock counts.
fn by(limit: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(limit).unwrap_or_else(|| now + NEVER)
}

/// A copy in the pool's `dir` of the `--block` engine at `engine`, which a launch elsewhere
/// removes once the lists it came from change.
fn keep(engine: &Path, dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir).map_err(|error| Failure::io(dir, error))?;
    let kept = dir.join("block.engine");
    fs::copy(engine, &kept).map_err(|error| Failure::io(&kept, error))?;
    Ok(kept)
}

/// Closes the browsers of a pool that drops, once one still starting started, and removes its
/// store. Its relays stop after.
impl Drop for Pool {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        while state.launching.is_some() {
            state = self.shared.wait(state, None);
        }
        state.closing = true;
        drop(state);
        self.shared.changed.notify_all();
        if let Some(reaper) = self.reaper.take() {
            reaper.join().ok();
        }
        fs::remove_dir_all(&self.shared.dir).ok();
    }
}
