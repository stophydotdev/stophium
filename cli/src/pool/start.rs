//! Starting a pool's browsers, each on a thread of its own and by one deadline, from its
//! proxy's exit lookup to its record. The thread owns the browser until then: it hands one
//! that was ready in time to the pool and closes one that was not. The job that asked for it
//! waits until that deadline or its own, whichever comes first.

use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, PoisonError, mpsc};
use std::thread;
use std::time::Instant;

use super::router::{Jobs, Router};
use super::state::{self, Persona, Running};
use super::{Guard, Shared, by, reaper};
use crate::block;
use crate::failure::{Code, Failure, Result};
use crate::launch;
use crate::proxy::{Lookup, Relay, Upstream};
use crate::session::Record;
use crate::watch::Watch;

/// Starts a browser for a job of `key`, letting go of the lock meanwhile, and waits for it
/// until [`Options::launch_timeout`](super::Options::launch_timeout) passed, or the job's own
/// `room` deadline, which fails with `stophium.timeout`. A browser that starts after the job
/// gave up joins the pool for the next.
pub(super) fn start<'a>(
    shared: &'a Arc<Shared>,
    mut state: Guard<'a>,
    key: &str,
    room: Instant,
) -> Result<Guard<'a>> {
    let id = state.number();
    let persona = state.persona(key, &shared.options, &shared.flags.launch)?;
    let deadline = by(shared.options.launch_timeout);
    let (done, started) = mpsc::channel();
    let starting = Arc::clone(shared);
    state.launching = Some((persona.clone(), false));
    let spawned = thread::Builder::new().spawn(move || {
        let launch = AssertUnwindSafe(|| starting.launch(id, &persona, deadline));
        let launched = panic::catch_unwind(launch);
        let failed = || Failure::new(Code::Launch, "the browser's start panicked");
        done.send(starting.started(id, launched.unwrap_or_else(|_| Err(failed()))))
            .ok();
    });
    if let Err(error) = spawned {
        state.launching = None;
        shared.changed.notify_all();
        let message = format!("no thread to start a browser: {error}");
        return Err(Failure::new(Code::Launch, message));
    }
    drop(state);
    let left = deadline.min(room).saturating_duration_since(Instant::now());
    let late = if room < deadline {
        Shared::no_room
    } else {
        Shared::late
    };
    let ready = (started.recv_timeout(left)).unwrap_or_else(|_| Err(late(shared)));
    ready.and_then(|()| shared.within(shared.state(), room))
}

impl Shared {
    /// Hands the browser `id` to the pool once it started, and tells the jobs that wait.
    fn started(&self, id: u64, launched: Result<Running>) -> Result<()> {
        let mut state = self.state();
        let added = launched.map(|running| state.add(id, running));
        state.launching = None;
        self.changed.notify_all();
        added
    }

    /// Starts the browser `id` showing `persona`, with the pool's flags, by `deadline`: from
    /// the proxy's exit lookup to its record. One that runs but was not ready in time is
    /// closed.
    fn launch(&self, id: u64, persona: &Persona, deadline: Instant) -> Result<Running> {
        let mut launch = self.flags.launch.clone();
        launch.block = block::Flags::default();
        launch.identity.seed = Some(persona.seed);
        launch.identity.device.clone_from(&persona.device);
        launch.proxy = persona.proxy.clone().or(launch.proxy);
        let lookup = Lookup {
            wait: deadline.saturating_duration_since(Instant::now()),
            ..Lookup::geojs()
        };
        let mut options = launch.options_by(&lookup)?;
        options.block.clone_from(&self.block);
        if let Some(upstream) = options.proxy.take_if(|proxy| proxy.login.is_some()) {
            options.proxy = Some(self.relay(upstream)?);
        }
        if Instant::now() >= deadline {
            return Err(self.late());
        }
        let chromium = launch::spawn_quiet(&options);
        let chromium = chromium.map_err(|error| Failure::new(Code::Launch, error))?;
        let jobs = Arc::new(Jobs::new(chromium.pid()));
        let mut running = Running {
            chromium,
            watch: None,
            jobs,
        };
        match self.ready(&mut running, &state::session(id), deadline) {
            Ok(()) => Ok(running),
            Err(failure) => {
                reaper::close(&self.store, id, running);
                Err(failure)
            }
        }
    }

    /// Waits until `deadline` at most for the browser `session` to open DevTools and for its
    /// watch to attach, then saves its record, and checks it did all that in time.
    fn ready(&self, running: &mut Running, session: &str, deadline: Instant) -> Result<()> {
        let left = || deadline.saturating_duration_since(Instant::now());
        let chromium = &mut running.chromium;
        let opened = launch::ready(chromium, &AtomicBool::new(false), left());
        opened.map_err(|error| Failure::new(Code::Launch, error))?;
        let jobs = Arc::clone(&running.jobs);
        let folder = self.store.folder(session)?;
        let router = Router::new(Arc::clone(&jobs), folder);
        running.watch = Watch::start(&chromium.ws_url, jobs, router);
        let watch = (running.watch.as_ref()).filter(|watch| watch.attached_within(left()));
        let watch = watch.ok_or_else(|| self.late())?;
        let waker = watch
            .waker()
            .filter(|waker| waker.set_nonblocking(true).is_ok());
        if let Some(waker) = waker {
            running.jobs.waker.set(waker).ok();
        }
        let record = Record {
            pid: chromium.pid().as_raw_nonzero().get(),
            ws_url: chromium.ws_url.clone(),
            shared_cache: chromium.shared_cache.clone(),
            allowed: self.flags.allow.allow.clone(),
            limits: self.flags.allow.limit.unwrap_or_default(),
            ..Record::default()
        };
        self.store.save(session, &record)?;
        if left().is_zero() {
            return Err(self.late());
        }
        Ok(())
    }

    /// The failure of a browser that did not start within [`Options::launch_timeout`].
    fn late(&self) -> Failure {
        let limit = self.options.launch_timeout;
        Failure::new(Code::Launch, format!("no browser started within {limit:?}"))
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
