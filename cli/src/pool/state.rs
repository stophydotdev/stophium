//! What a pool keeps under its lock: its browsers, and the identities its jobs name.

mod identities;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::Options;
use super::router::Jobs;
use crate::cookies::Cookie;
use crate::launch;
use crate::watch::Watch;
pub(super) use identities::Ended;
use identities::Identity;

/// The pool's browsers and identities.
#[derive(Default)]
pub(super) struct State {
    pub(super) browsers: Vec<Browser>,
    identities: HashMap<String, Identity>,
    /// The number of the last browser or job named.
    named: u64,
    /// The proxy the next new persona takes.
    turn: usize,
    /// The persona of the browser a job is starting, and whether it retired meanwhile. One
    /// starts at a time, so the jobs that wait meanwhile fill it before another starts.
    pub(super) launching: Option<(Persona, bool)>,
    /// Whether the pool is dropping.
    pub(super) closing: bool,
}

/// One browser: the session in the pool's store named for its id.
pub(super) struct Browser {
    id: u64,
    /// What runs it, until the reaper takes it to close it.
    running: Option<Running>,
    persona: Persona,
    /// The jobs running in it.
    leases: usize,
    /// The jobs it took since it started.
    jobs: usize,
    retired: bool,
    /// When a job last came or went.
    used: Instant,
}

/// What the pool started for a browser and stops: its Chromium, the watch that guards and
/// records its tabs, and the context openers that took too long.
pub(super) struct Running {
    pub(super) chromium: launch::Browser,
    pub(super) watch: Watch<Jobs>,
    pub(super) jobs: Arc<Jobs>,
    pub(super) late: Vec<JoinHandle<()>>,
}

/// What a browser shows every site: its device, the seed of its noise, and its proxy.
#[derive(Clone, PartialEq)]
pub(super) struct Persona {
    pub(super) device: Option<PathBuf>,
    pub(super) seed: u64,
    pub(super) proxy: Option<String>,
}

/// The room a job took: its browser and what the browser's jobs share with its watch, the
/// number of its context, and what it shows.
pub(super) struct Slot {
    pub(super) browser: u64,
    pub(super) jobs: Arc<Jobs>,
    pub(super) job: u64,
    pub(super) persona: Persona,
    pub(super) cookies: Vec<Cookie>,
}

/// The session in the pool's store of the browser `id`.
pub(super) fn session(id: u64) -> String {
    format!("b{id}")
}

/// The browser context of the job `id`.
pub(super) fn context(id: u64) -> String {
    format!("j{id}")
}

impl Browser {
    /// Its id and what runs it, unless the reaper took it.
    pub(super) fn take(&mut self) -> Option<(u64, Running)> {
        Some((self.id, self.running.take()?))
    }
}

/// What a job does next.
pub(super) enum Next {
    /// Runs in this room.
    Run(Slot),
    /// Starts a browser.
    Start,
    /// Waits for a job to end or a browser to close; `true` when it retired an idle browser
    /// for the reaper to close.
    Wait(bool),
}

impl State {
    /// What a job of `key` does next: waits while another job of the identity runs, takes room
    /// in a browser that has some, starts one when it may, or else waits.
    pub(super) fn next(&mut self, key: &str, options: &Options) -> Next {
        if (self.identities.get(key)).is_some_and(|identity| identity.leased) {
            return Next::Wait(false);
        }
        if let Some(slot) = self.take(key, options) {
            return Next::Run(slot);
        }
        if self.may_launch(options) {
            return Next::Start;
        }
        Next::Wait(self.make_room(options))
    }

    /// Takes room for a job of `key` in the first browser with room that shows its identity's
    /// persona, or any for a new identity, so browsers fill in turn.
    fn take(&mut self, key: &str, options: &Options) -> Option<Slot> {
        let wanted = self.shown(key);
        let browser = self.browsers.iter_mut().find(|browser| {
            let shows = wanted
                .as_ref()
                .is_none_or(|persona| *persona == browser.persona);
            shows && !browser.retired && browser.leases < options.contexts
        })?;
        let jobs = Arc::clone(&browser.running.as_ref()?.jobs);
        browser.leases += 1;
        browser.jobs += 1;
        browser.retired = browser.jobs >= options.jobs;
        browser.used = Instant::now();
        let (id, persona) = (browser.id, browser.persona.clone());
        let job = self.number();
        let identity = self
            .identities
            .entry(key.to_owned())
            .or_insert_with(Identity::new);
        identity.persona = Some(persona.clone());
        identity.leased = true;
        identity.used = Instant::now();
        let cookies = identity.cookies.clone();
        self.trim(options.identities);
        Some(Slot {
            browser: id,
            jobs,
            job,
            persona,
            cookies,
        })
    }

    /// Whether a job may start a browser: none is starting, fewer than the most are open, and
    /// the machine is below its ceilings unless no browser runs at all.
    fn may_launch(&self, options: &Options) -> bool {
        let none = self.browsers.is_empty();
        let free = self.launching.is_none() && self.browsers.len() < options.browsers;
        free && (none || !options.overloaded())
    }

    /// Retires a browser that runs no job, when the most browsers are open and none is closing:
    /// a job that found no room cannot use it, and once the reaper closes it, one the job can
    /// use may start. Whether it retired one.
    fn make_room(&mut self, options: &Options) -> bool {
        let closing = (self.browsers.iter()).any(|browser| browser.retired && browser.leases == 0);
        if closing || self.browsers.len() < options.browsers {
            return false;
        }
        let idle = (self.browsers.iter_mut()).find(|browser| browser.leases == 0);
        idle.map(|browser| browser.retired = true).is_some()
    }

    pub(super) fn number(&mut self) -> u64 {
        self.named += 1;
        self.named
    }

    /// Adds the browser a job started. One whose persona retired while it started takes no
    /// job, and the reaper closes it.
    pub(super) fn add(&mut self, id: u64, running: Running, persona: Persona) {
        let retired = self.launching.take().is_some_and(|(_, retired)| retired);
        self.browsers.push(Browser {
            id,
            running: Some(running),
            persona,
            leases: 0,
            jobs: 0,
            retired,
            used: Instant::now(),
        });
    }

    /// Keeps a context opener of the browser `id` that took too long, for the reaper to wait
    /// for before it removes the browser's files.
    pub(super) fn late(&mut self, id: u64, opener: JoinHandle<()>) {
        let browser = self.browsers.iter_mut().find(|browser| browser.id == id);
        match browser.and_then(|browser| browser.running.as_mut()) {
            Some(running) => running.late.push(opener),
            None => drop(opener.join()),
        }
    }

    /// Frees the room of the job of `key` in `slot`, retiring its browser when the job `lost`
    /// it, and lets the identity's next job start.
    pub(super) fn leave(&mut self, key: &str, slot: &Slot, lost: bool) {
        if let Some(browser) = (self.browsers.iter_mut()).find(|browser| browser.id == slot.browser)
        {
            browser.leases = browser.leases.saturating_sub(1);
            browser.used = Instant::now();
            browser.retired |= lost;
        }
        if let Some(identity) = self.identities.get_mut(key) {
            identity.leased = false;
        }
    }

    /// Retires each browser that ran no job for `idle`, and takes what runs each retired one
    /// whose last job ended, for the reaper to close.
    pub(super) fn retire_idle(&mut self, idle: Duration) -> Vec<(u64, Running)> {
        let now = Instant::now();
        let free = (self.browsers.iter_mut()).filter(|browser| browser.leases == 0);
        let closing = free.filter_map(|browser| {
            browser.retired |= now.duration_since(browser.used) >= idle;
            browser.retired.then(|| browser.take()).flatten()
        });
        closing.collect()
    }

    /// Forgets the browsers the reaper took and closed.
    pub(super) fn forget_closed(&mut self) {
        self.browsers.retain(|browser| browser.running.is_some());
    }

    /// How long until the next browser that runs no job has been idle for `idle`; `None` when
    /// every browser runs one.
    pub(super) fn next_idle(&self, idle: Duration) -> Option<Duration> {
        let now = Instant::now();
        let free = (self.browsers.iter()).filter(|browser| browser.leases == 0);
        let due = free.filter_map(|browser| browser.used.checked_add(idle));
        due.map(|at| at.saturating_duration_since(now)).min()
    }
}
