//! A pool of browsers for a program that runs many jobs at once, after Crawlee's `BrowserPool`
//! and `SessionPool`. Each browser is a session in the pool's own store and each job a browser
//! context in one, so a job runs the commands an agent runs, through the runner `batch` uses.
//!
//! A job names an identity. Its device and proxy exit are its browser's, and its cookies go
//! from job to job, so its jobs run in browsers that show its device and exit: the browser it
//! first landed in, or a new one started like it. An identity that gets blocked too often, or
//! is used too often, retires with the browsers that show it; the next job under its name gets
//! a new browser's device and exit and no cookies.

mod lease;
mod options;
mod state;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use clap::Parser;
use rustix::process::{Pid, WaitOptions, waitpid};

use crate::allow::Allow;
use crate::failure::{Code, Failure, Result};
use crate::identity::random_seed;
use crate::launch::Launch;
use crate::proxy::{Relay, Upstream};
use crate::session::Store;
pub use lease::Lease;
pub use options::Options;
use state::{Browser, Persona, State};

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
    /// Each proxy with a login, and the relay that serves it.
    relays: Mutex<Vec<(Upstream, Upstream)>>,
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

    fn wait<'a>(&self, state: Guard<'a>, limit: Duration) -> Guard<'a> {
        let waited = self.changed.wait_timeout(state, limit);
        waited.unwrap_or_else(PoisonError::into_inner).0
    }
}

impl Pool {
    /// A pool with no browser open yet: the first job starts one.
    ///
    /// # Errors
    ///
    /// `stophium.usage` when `options.flags` are not flags `stophium mcp` takes.
    pub fn new(options: Options) -> Result<Self> {
        let flags = PoolFlags::try_parse_from(&options.flags).map_err(|error| {
            let message = error.render().to_string();
            Failure::new(Code::Usage, format!("pool flags: {}", message.trim_end()))
        })?;
        let dir = std::env::temp_dir().join(format!("stophium-pool-{:016x}", random_seed()));
        let shared = Arc::new(Shared {
            store: Store::at(dir.join("sessions")),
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
            relays,
            reaper,
        })
    }

    /// Takes room for one job of the identity `key` in a browser with room, starting one while
    /// there are fewer than [`Options::browsers`] and the machine has room, else waiting for a
    /// job to end. The job ends when the lease drops.
    ///
    /// # Errors
    ///
    /// `stophium.timeout` once it waited [`Options::wait_timeout`], `stophium.launch` when a
    /// browser does not start in time, and the failure of the context it could not open.
    pub fn lease(&self, key: &str) -> Result<Lease<'_>> {
        let deadline = Instant::now().checked_add(self.options.wait_timeout);
        let mut state = self.shared.state();
        let slot = loop {
            state = match state.take(key, &self.options) {
                Some(slot) => break slot,
                None if state.may_launch(&self.options) => self.start(state, key)?,
                None => self.wait(state, deadline)?,
            };
        };
        drop(state);
        Lease::open(self, key, slot)
    }

    /// Starts a browser for a job of `key`, letting go of the lock meanwhile.
    fn start<'a>(&'a self, mut state: Guard<'a>, key: &str) -> Result<Guard<'a>> {
        let id = state.number();
        let persona = state.persona(key, &self.options, &self.flags.launch);
        state.launching = true;
        drop(state);
        let started = persona.and_then(|persona| Ok((self.launch(id, &persona)?, persona)));
        state = self.shared.state();
        state.launching = false;
        self.shared.changed.notify_all();
        let (pid, shown) = started?;
        state.add(id, pid, shown);
        Ok(state)
    }

    /// Waits for a job to end or a browser to close, until `deadline`; `None` waits for ever.
    fn wait<'a>(&'a self, state: Guard<'a>, deadline: Option<Instant>) -> Result<Guard<'a>> {
        let left = deadline.map_or(POLL, |at| at.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            let waited = self.options.wait_timeout;
            let message = format!("no browser had room for the job within {waited:?}");
            return Err(Failure::new(Code::Timeout, message));
        }
        Ok(self.shared.wait(state, left.min(POLL)))
    }

    /// How many browsers are open, counting retired ones that still run jobs.
    #[must_use]
    pub fn browsers(&self) -> usize {
        self.shared.state().browsers.len()
    }

    /// Starts the browser `id` showing `persona`, with the pool's flags, and returns its pid.
    fn launch(&self, id: u64, persona: &Persona) -> Result<i32> {
        let mut launch = self.flags.launch.clone();
        launch.identity.seed = Some(persona.seed);
        launch.identity.device.clone_from(&persona.device);
        launch.proxy = persona.proxy.clone().or(launch.proxy);
        let mut options = launch.options()?;
        if let Some(upstream) = options.proxy.take_if(|proxy| proxy.login.is_some()) {
            options.proxy = Some(self.relay(upstream)?);
        }
        options.allowed.clone_from(&self.flags.allow.allow);
        options.limits = self.flags.allow.limit.unwrap_or_default();
        options.ready = Some(self.options.launch_timeout);
        let (record, ..) = self.shared.store.open(&state::session(id), &options)?;
        Ok(record.pid)
    }

    /// The relay this process serves for `upstream`, started on first use.
    fn relay(&self, upstream: Upstream) -> Result<Upstream> {
        let mut relays = self.relays.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, local)) = relays.iter().find(|(served, _)| *served == upstream) {
            return Ok(local.clone());
        }
        let relay = Relay::bind(&upstream).map_err(|error| Failure::new(Code::Proxy, error))?;
        let local = relay.spawn();
        relays.push((upstream, local.clone()));
        Ok(local)
    }
}

/// Closes the browsers of a pool that drops, and removes its store.
impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.state().closing = true;
        self.shared.changed.notify_all();
        if let Some(reaper) = self.reaper.take() {
            reaper.join().ok();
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
            shared.wait(state, next.unwrap_or(shared.idle))
        } else {
            drop(state);
            close(shared, &closing)
        };
    }
    let all: Vec<_> = state.browsers.iter().map(Browser::named).collect();
    drop(state);
    drop(close(shared, &all));
}

/// Closes the browsers `named`, each an id and a pid, and forgets them. A session's browser is
/// a child of the process that started it, so this process reaps it: a program that runs for
/// long would otherwise collect one exited process per browser.
fn close<'a>(shared: &'a Shared, named: &[(u64, i32)]) -> Guard<'a> {
    for (id, pid) in named {
        shared.store.close(&state::session(*id)).ok();
        if let Some(pid) = Pid::from_raw(*pid) {
            waitpid(Some(pid), WaitOptions::NOHANG).ok();
        }
    }
    let mut state = shared.state();
    state
        .browsers
        .retain(|browser| !named.contains(&browser.named()));
    shared.changed.notify_all();
    state
}
