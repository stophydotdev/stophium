//! Starting a pool's browsers: each by one deadline, from its proxy's exit lookup to its
//! record. One that runs but is late goes to the reaper to close, so no job waits for that.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use super::router::Router;
use super::state::{self, Persona, Running};
use super::{Guard, Pool, by};
use crate::block;
use crate::failure::{Code, Failure, Result};
use crate::launch;
use crate::proxy::{Lookup, Relay, Upstream};
use crate::session::Record;
use crate::watch::Watch;

impl Pool {
    /// Starts a browser for a job of `key`, letting go of the lock meanwhile. One that runs but
    /// is not ready within [`Options::launch_timeout`] goes to the reaper to close, so the job
    /// waits no longer.
    pub(super) fn start<'a>(&'a self, mut state: Guard<'a>, key: &str) -> Result<Guard<'a>> {
        let id = state.number();
        let persona = state.persona(key, &self.options, &self.flags.launch)?;
        state.launching = Some((persona.clone(), false));
        drop(state);
        let started = self.launch(id, &persona, by(self.options.launch_timeout));
        state = self.shared.state();
        self.shared.changed.notify_all();
        let (running, ready) = started.inspect_err(|_| state.launching = None)?;
        state.add(id, running, ready.is_ok());
        ready.map(|()| state)
    }

    /// Starts the browser `id` showing `persona`, with the pool's flags, by `deadline`: from
    /// the proxy's exit lookup to Chromium's start. Once Chromium runs, it comes back with
    /// whether its DevTools, its watch and its record were ready by then too.
    fn launch(
        &self,
        id: u64,
        persona: &Persona,
        deadline: Instant,
    ) -> Result<(Running, Result<()>)> {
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
        let mut running = Running {
            chromium,
            watch: None,
            jobs: Arc::default(),
        };
        let ready = self.ready(&mut running, &state::session(id), deadline);
        Ok((running, ready))
    }

    /// Waits until `deadline` at most for the browser `session` to open DevTools and for its
    /// watch to attach, then saves its record.
    fn ready(&self, running: &mut Running, session: &str, deadline: Instant) -> Result<()> {
        let left = || deadline.saturating_duration_since(Instant::now());
        let chromium = &mut running.chromium;
        let opened = launch::ready(chromium, &AtomicBool::new(false), left());
        opened.map_err(|error| Failure::new(Code::Launch, error))?;
        let jobs = Arc::clone(&running.jobs);
        let router = Router::new(Arc::clone(&jobs), self.shared.store.folder(session)?);
        running.watch = Watch::start(&chromium.ws_url, jobs, router);
        let watch = (running.watch.as_ref()).filter(|watch| watch.attached_within(left()));
        let watch = watch.ok_or_else(|| self.late())?;
        if let Some(waker) = watch.waker() {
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
        if left().is_zero() {
            return Err(self.late());
        }
        self.shared.store.save(session, &record)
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
