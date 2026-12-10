//! A pool of browsers for a program that runs many jobs at once, after Crawlee's `BrowserPool`
//! and `SessionPool`. Each browser is a session in the pool's own store and each job a browser
//! context in one, so a job runs the commands an agent runs, through the runner `batch` uses.
//!
//! A job names an identity. Its device and proxy exit are its browser's, and its cookies go
//! from job to job, so its jobs run one at a time in browsers that show its device and exit:
//! the browser it first landed in, or a new one started like it. An identity that gets blocked
//! too often, or is used too often, retires with the browsers that show it; the next job under
//! its name gets a new browser's device and exit and no cookies.

mod lease;
mod options;
mod state;
#[cfg(test)]
mod tests;

use std::fs;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use clap::Parser;

use crate::allow::Allow;
use crate::block;
use crate::failure::{Code, Failure, Result};
use crate::identity::random_seed;
use crate::launch::{self, Launch};
use crate::proxy::{Lookup, Relay, Served, Upstream};
use crate::session::{Record, Store};
pub use lease::Lease;
pub use options::Options;
use state::{Browser, Next, Persona, State};

/// How often a job that waits for room checks the machine's load again, as Crawlee does.
const POLL: Duration = Duration::from_millis(500);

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
    options: Options,
    flags: PoolFlags,
    /// The `--block` engine every browser loads, compiled as the pool starts and kept in its
    /// folder.
    block: Option<PathBuf>,
    /// Each proxy with a login, and the relay that serves it until the pool drops.
    relays: Mutex<Vec<(Upstream, Served)>>,
    reaper: Option<JoinHandle<()>>,
}

/// What the pool shares with the thread that closes retired browsers.
struct Shared {
    store: Store,
    dir: PathBuf,
    state: Mutex<State>,
    /// Told whenever a browser or a job comes or goes.
    changed: Condvar,
    idle: Duration,
}

/// The pool's state, locked.
type Guard<'a> = MutexGuard<'a, State>;

impl Shared {
    fn state(&self) -> Guard<'_> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// `stophium.usage` when `options.flags` are not flags `stophium mcp` takes, and the
    /// failure to get the filter lists `--block` needs.
    pub fn new(options: Options) -> Result<Self> {
        let flags = PoolFlags::try_parse_from(&options.flags).map_err(|error| {
            let message = error.render().to_string();
            Failure::new(Code::Usage, format!("pool flags: {}", message.trim_end()))
        })?;
        let dir = std::env::temp_dir().join(format!("stophium-pool-{:016x}", random_seed()));
        let block = block::engine(&flags.launch.block)?;
        let block = block.map(|engine| keep(&engine, &dir)).transpose()?;
        let shared = Arc::new(Shared {
            store: Store::pooled(dir.join("sessions")),
            dir,
            state: Mutex::default(),
            changed: Condvar::new(),
            idle: options.idle,
        });
        let reaping = Arc::clone(&shared);
        let reaper = Some(thread::spawn(move || reap(&reaping)));
        let relays = Mutex::default();
        Ok(Self {
            shared,
            options,
            flags,
            block,
            relays,
            reaper,
        })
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
        let deadline = Instant::now().checked_add(self.options.wait_timeout);
        let mut state = self.shared.state();
        let slot = loop {
            state = match state.next(key, &self.options) {
                Next::Run(slot) => break slot,
                Next::Start => self.start(state, key)?,
                Next::Wait(retired) => self.wait(state, deadline, retired)?,
            };
        };
        drop(state);
        Lease::open(self, key, slot)
    }

    /// Starts a browser for a job of `key`, letting go of the lock meanwhile.
    fn start<'a>(&'a self, mut state: Guard<'a>, key: &str) -> Result<Guard<'a>> {
        let id = state.number();
        let persona = state.persona(key, &self.options, &self.flags.launch)?;
        state.launching = true;
        drop(state);
        let started = self.launch(id, &persona);
        state = self.shared.state();
        state.launching = false;
        self.shared.changed.notify_all();
        state.add(id, started?, persona);
        Ok(state)
    }

    /// Waits for a job to end or a browser to close, first waking the reaper when it `retired`
    /// one; fails once `deadline` has passed, even when room came with it. `None` waits for
    /// ever.
    fn wait<'a>(
        &'a self,
        state: Guard<'a>,
        deadline: Option<Instant>,
        retired: bool,
    ) -> Result<Guard<'a>> {
        if retired {
            self.shared.changed.notify_all();
        }
        let left = deadline.map_or(POLL, |at| at.saturating_duration_since(Instant::now()));
        let state = self.shared.wait(state, Some(left.min(POLL)));
        if deadline.is_some_and(|at| Instant::now() >= at) {
            let waited = self.options.wait_timeout;
            let message = format!("no browser had room for the job within {waited:?}");
            return Err(Failure::new(Code::Timeout, message));
        }
        Ok(state)
    }

    /// How many browsers are open, counting retired ones that still run jobs.
    #[must_use]
    pub fn browsers(&self) -> usize {
        self.shared.state().browsers.len()
    }

    /// Starts the browser `id` showing `persona`, with the pool's flags, within
    /// [`Options::launch_timeout`] from the proxy's exit lookup to its record.
    fn launch(&self, id: u64, persona: &Persona) -> Result<launch::Browser> {
        let (started, limit) = (Instant::now(), self.options.launch_timeout);
        let left = || limit.saturating_sub(started.elapsed());
        let late = || Failure::new(Code::Launch, format!("no browser started within {limit:?}"));
        let mut launch = self.flags.launch.clone();
        launch.block = block::Flags::default();
        launch.identity.seed = Some(persona.seed);
        launch.identity.device.clone_from(&persona.device);
        launch.proxy = persona.proxy.clone().or(launch.proxy);
        let lookup = Lookup {
            wait: left(),
            ..Lookup::geojs()
        };
        let mut options = launch.options_by(&lookup)?;
        options.block.clone_from(&self.block);
        if let Some(upstream) = options.proxy.take_if(|proxy| proxy.login.is_some()) {
            options.proxy = Some(self.relay(upstream)?);
        }
        if left().is_zero() {
            return Err(late());
        }
        options.ready = Some(left());
        let launched = launch::launch_quiet(&options);
        let chromium = launched.map_err(|error| Failure::new(Code::Launch, error))?;
        let record = Record {
            pid: chromium.pid().as_raw_nonzero().get(),
            ws_url: chromium.ws_url.clone(),
            shared_cache: chromium.shared_cache.clone(),
            allowed: self.flags.allow.allow.clone(),
            limits: self.flags.allow.limit.unwrap_or_default(),
            ..Record::default()
        };
        let session = state::session(id);
        let saved = self.shared.store.save(&session, &record);
        let ready = saved.and_then(|()| (!left().is_zero()).then_some(()).ok_or_else(late));
        if let Err(failure) = ready {
            self.shared.store.forget(&session, &record).ok();
            return Err(failure);
        }
        Ok(chromium)
    }

    /// The relay this pool serves for `upstream`, started on first use.
    fn relay(&self, upstream: Upstream) -> Result<Upstream> {
        let mut relays = self.relays.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, served)) = relays.iter().find(|(served, _)| *served == upstream) {
            return Ok(served.local.clone());
        }
        let relay = Relay::bind(&upstream).map_err(|error| Failure::new(Code::Proxy, error))?;
        let served = relay.spawn();
        let local = served.local.clone();
        relays.push((upstream, served));
        Ok(local)
    }
}

/// A copy in the pool's `dir` of the `--block` engine at `engine`, which a launch elsewhere
/// removes once the lists it came from change.
fn keep(engine: &Path, dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir).map_err(|error| Failure::io(dir, error))?;
    let kept = dir.join("block.engine");
    fs::copy(engine, &kept).map_err(|error| Failure::io(&kept, error))?;
    Ok(kept)
}

/// Closes the browsers of a pool that drops, waits for context openers that took too long,
/// and removes its store. Its relays stop after.
impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.state().closing = true;
        self.shared.changed.notify_all();
        if let Some(reaper) = self.reaper.take() {
            reaper.join().ok();
        }
        let late = mem::take(&mut self.shared.state().late);
        for opener in late {
            opener.join().ok();
        }
        fs::remove_dir_all(&self.shared.dir).ok();
    }
}

/// Retires browsers idle for longer than the pool allows and closes retired ones once their
/// last job ends, until the pool drops; then closes every browser.
fn reap(shared: &Shared) {
    let mut state = shared.state();
    while !state.closing {
        let closing = state.retire_idle(shared.idle);
        state = if closing.is_empty() {
            let next = state.next_idle(shared.idle);
            shared.wait(state, next)
        } else {
            drop(state);
            close(shared, closing)
        };
    }
    let all = (state.browsers.iter_mut())
        .filter_map(Browser::take)
        .collect();
    drop(state);
    drop(close(shared, all));
}

/// Closes each browser, by its id and its Chromium, and forgets them: their sessions go, and
/// each Chromium is stopped and reaped as it drops.
fn close(shared: &Shared, closing: Vec<(u64, launch::Browser)>) -> Guard<'_> {
    for (id, chromium) in closing {
        shared.store.close(&state::session(id)).ok();
        drop(chromium);
    }
    let mut state = shared.state();
    state.forget_closed();
    shared.changed.notify_all();
    state
}
