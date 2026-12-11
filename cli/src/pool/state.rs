//! What a pool keeps under its lock: its browsers, and the identities its jobs name.

mod identities;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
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
    /// The identity of each job running now, by its key. A key runs one job at a time.
    active: HashMap<String, Identity>,
    /// The identities kept between their jobs, by key: [`Options::identities`] at most.
    kept: HashMap<String, Identity>,
    /// The number of the last browser or job named.
    named: u64,
    /// The proxy the next new persona takes.
    turn: usize,
    /// The persona of the browser a job is starting, and whether it retired meanwhile. One
    /// starts at a time, so the jobs that wait meanwhile fill it before another starts.
    pub(super) launching: Option<(Persona, bool)>,
    /// Whether the pool is dropping.
    pub(super) closing: bool,
    /// Each job opening or closing its browser context now, by number: its browser's jobs and
    /// when the step is due. The reaper fails a browser a step is late in.
    pub(super) due: HashMap<u64, (Arc<Jobs>, Instant)>,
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

/// What the pool started for a browser and stops: its Chromium, and the watch that guards and
/// records its tabs once Chromium opened DevTools.
pub(super) struct Running {
    pub(super) chromium: launch::Browser,
    pub(super) watch: Option<Watch<Jobs>>,
    pub(super) jobs: Arc<Jobs>,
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

    /// Retires it once it ran no job for `idle`, and once it failed.
    fn retire(&mut self, now: Instant, idle: Duration) {
        let idle = self.leases == 0 && now.duration_since(self.used) >= idle;
        self.retired |= idle || !self.watched();
    }

    /// Whether its watch still runs: without it, no new tab of a job is guarded.
    fn watched(&self) -> bool {
        (self.running.as_ref()).is_some_and(|running| running.jobs.runs())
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
        if self.active.contains_key(key) {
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

    /// Takes room for a job of `key` in the first watched browser with room that shows its
    /// identity's persona, or any for a new identity, so browsers fill in turn.
    fn take(&mut self, key: &str, options: &Options) -> Option<Slot> {
        let wanted = self.shown(key);
        let browser = self.browsers.iter_mut().find(|browser| {
            let shows = wanted
                .as_ref()
                .is_none_or(|persona| *persona == browser.persona);
            shows && !browser.retired && browser.watched() && browser.leases < options.contexts
        })?;
        let jobs = Arc::clone(&browser.running.as_ref()?.jobs);
        browser.leases += 1;
        browser.jobs += 1;
        browser.retired = browser.jobs >= options.jobs;
        browser.used = Instant::now();
        let (id, persona) = (browser.id, browser.persona.clone());
        let job = self.number();
        let mut identity = self.kept.remove(key).unwrap_or_else(Identity::new);
        identity.persona = Some(persona.clone());
        let cookies = identity.cookies.clone();
        self.active.insert(key.to_owned(), identity);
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

    /// Adds the browser `id` a job started, with the persona it launched. One whose persona
    /// retired while it started takes no job, and the reaper closes it.
    pub(super) fn add(&mut self, id: u64, running: Running) {
        let Some((persona, retired)) = self.launching.take() else {
            return;
        };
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

    /// Frees the room of the job of `key` in `slot`, retiring its browser when the job `lost`
    /// it, and keeps the identity for its next job: [`State::trim`] then keeps to the most.
    pub(super) fn leave(&mut self, key: &str, slot: &Slot, lost: bool) {
        if let Some(browser) = (self.browsers.iter_mut()).find(|browser| browser.id == slot.browser)
        {
            browser.leases = browser.leases.saturating_sub(1);
            browser.used = Instant::now();
            browser.retired |= lost;
        }
        if let Some(mut identity) = self.active.remove(key) {
            identity.used = Instant::now();
            self.kept.insert(key.to_owned(), identity);
        }
    }

    /// Fails each browser a job's step is late in, then retires each that ran no job for
    /// `idle` and each that failed. Takes what runs each retired one whose last job ended, for
    /// the reaper to close and remove.
    pub(super) fn retire_idle(&mut self, idle: Duration) -> Vec<(u64, Running)> {
        let now = Instant::now();
        for (jobs, _) in self.due.values().filter(|(_, due)| *due <= now) {
            jobs.fail();
        }
        for browser in &mut self.browsers {
            browser.retire(now, idle);
        }
        let done = |browser: &&mut Browser| browser.retired && browser.leases == 0;
        (self.browsers.iter_mut().filter(done))
            .filter_map(Browser::take)
            .collect()
    }

    /// Forgets the browsers the reaper took and closed.
    pub(super) fn forget_closed(&mut self) {
        self.browsers.retain(|browser| browser.running.is_some());
    }

    /// How long until the next browser that runs no job has been idle for `idle`, or a job's
    /// step is due; `None` when neither comes.
    pub(super) fn next_idle(&self, idle: Duration) -> Option<Duration> {
        let now = Instant::now();
        let free = (self.browsers.iter()).filter(|browser| browser.leases == 0);
        let idle = free.filter_map(|browser| browser.used.checked_add(idle));
        let due = idle.chain(self.due.values().map(|(_, due)| *due));
        due.map(|at| at.saturating_duration_since(now)).min()
    }
}
