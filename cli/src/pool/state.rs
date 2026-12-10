//! What a pool keeps under its lock: its browsers, and the identities its jobs name.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::Options;
use crate::cookies::Cookie;
use crate::failure::{Code, Failure, Result};
use crate::identity::random_seed;
use crate::launch::Launch;

/// How much a good job takes off its identity's error score, as in Crawlee.
const GOOD: f64 = 0.5;

/// The pool's browsers and identities.
#[derive(Default)]
pub(super) struct State {
    pub(super) browsers: Vec<Browser>,
    identities: HashMap<String, Identity>,
    /// The number of the last browser or job named.
    named: u64,
    /// The proxy the next new persona takes.
    turn: usize,
    /// Whether a job is starting a browser. One starts at a time, so the jobs that wait
    /// meanwhile fill it before another starts.
    pub(super) launching: bool,
    /// Whether the pool is dropping.
    pub(super) closing: bool,
}

/// One browser: the session in the pool's store named for its id.
pub(super) struct Browser {
    pub(super) id: u64,
    pid: i32,
    persona: Persona,
    /// The jobs running in it.
    leases: usize,
    /// The jobs it took since it started.
    jobs: usize,
    retired: bool,
    closing: bool,
    /// When a job last came or went.
    used: Instant,
}

/// What a browser shows every site: its device, the seed of its noise, and its proxy.
#[derive(Clone, PartialEq)]
pub(super) struct Persona {
    pub(super) device: Option<PathBuf>,
    pub(super) seed: u64,
    pub(super) proxy: Option<String>,
}

/// What the jobs under one name share.
struct Identity {
    /// The persona of its browsers, once its first job took one.
    persona: Option<Persona>,
    cookies: Vec<Cookie>,
    uses: u32,
    errors: f64,
    used: Instant,
}

/// The room a job took: its browser, the number of its context, and what it shows.
pub(super) struct Slot {
    pub(super) browser: u64,
    pub(super) job: u64,
    pub(super) persona: Persona,
    pub(super) cookies: Vec<Cookie>,
}

/// How the job in `slot` went, and the cookies it left when its browser could still say.
pub(super) struct Ended<'a> {
    pub(super) slot: &'a Slot,
    pub(super) bad: bool,
    pub(super) lost: bool,
    pub(super) cookies: Option<Vec<Cookie>>,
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
    /// Its id and its pid.
    pub(super) fn named(&self) -> (u64, i32) {
        (self.id, self.pid)
    }
}

impl State {
    /// Takes room for a job of `key` in the first browser with room that shows its identity's
    /// persona, or any for a new identity, so browsers fill in turn.
    pub(super) fn take(&mut self, key: &str, options: &Options) -> Option<Slot> {
        let wanted = self.identity(key, options.identities).persona.clone();
        let browser = self.browsers.iter_mut().find(|browser| {
            let shows = wanted
                .as_ref()
                .is_none_or(|persona| *persona == browser.persona);
            shows && !browser.retired && browser.leases < options.contexts
        })?;
        browser.leases += 1;
        browser.jobs += 1;
        browser.retired = browser.jobs >= options.jobs;
        browser.used = Instant::now();
        let (id, persona) = (browser.id, browser.persona.clone());
        let job = self.number();
        let identity = self.identity(key, options.identities);
        identity.persona = Some(persona.clone());
        let cookies = identity.cookies.clone();
        Some(Slot {
            browser: id,
            job,
            persona,
            cookies,
        })
    }

    /// Whether a job may start a browser: none is starting, fewer than the most are open, and
    /// the machine is below its ceilings unless no open browser takes jobs.
    pub(super) fn may_launch(&self, options: &Options) -> bool {
        let none = self.browsers.iter().all(|browser| browser.retired);
        !self.launching && self.browsers.len() < options.browsers && (none || !options.overloaded())
    }

    pub(super) fn number(&mut self) -> u64 {
        self.named += 1;
        self.named
    }

    /// The persona of a new browser for `key`: its identity's, or else a random seed, a device
    /// picked with it from `launch`, and the next proxy.
    pub(super) fn persona(
        &mut self,
        key: &str,
        options: &Options,
        launch: &Launch,
    ) -> Result<Persona> {
        if let Some(persona) = &self.identity(key, options.identities).persona {
            return Ok(persona.clone());
        }
        let seed = random_seed();
        let identity = crate::identity::Identity {
            seed: Some(seed),
            ..launch.identity.clone()
        };
        let device = identity
            .device()
            .map_err(|error| Failure::new(Code::Usage, error))?;
        let turn = self.turn % options.proxies.len().max(1);
        self.turn += 1;
        let proxy = options.proxies.get(turn).cloned();
        Ok(Persona {
            device,
            seed,
            proxy,
        })
    }

    pub(super) fn add(&mut self, id: u64, pid: i32, persona: Persona) {
        self.browsers.push(Browser {
            id,
            pid,
            persona,
            leases: 0,
            jobs: 0,
            retired: false,
            closing: false,
            used: Instant::now(),
        });
    }

    /// Frees a job's room in the browser `id`, and retires a browser the job `lost`.
    pub(super) fn leave(&mut self, id: u64, lost: bool) {
        if let Some(browser) = self.browsers.iter_mut().find(|browser| browser.id == id) {
            browser.leases = browser.leases.saturating_sub(1);
            browser.used = Instant::now();
            browser.retired |= lost;
        }
    }

    /// Ends the job of `key` in `slot`: frees its room and, while the identity still shows the
    /// slot's persona, keeps its cookies and scores it. An identity past a limit retires with
    /// the browsers that show it.
    pub(super) fn end(&mut self, key: &str, ended: Ended<'_>, options: &Options) {
        let slot = ended.slot;
        self.leave(slot.browser, ended.lost);
        let shown = |identity: &&mut Identity| identity.persona.as_ref() == Some(&slot.persona);
        let Some(identity) = self.identities.get_mut(key).filter(shown) else {
            return;
        };
        identity.uses += 1;
        identity.errors = if ended.bad {
            identity.errors + 1.0
        } else {
            (identity.errors - GOOD).max(0.0)
        };
        identity.used = Instant::now();
        if let Some(cookies) = ended.cookies {
            identity.cookies = cookies;
        }
        if identity.errors >= options.max_errors || identity.uses >= options.max_uses {
            self.identities.remove(key);
            self.retire(&slot.persona);
        }
    }

    /// Retires the browsers that show `persona`.
    fn retire(&mut self, persona: &Persona) {
        for browser in (self.browsers.iter_mut()).filter(|browser| browser.persona == *persona) {
            browser.retired = true;
        }
    }

    /// Retires each browser that ran no job for `idle`, and marks closing and names the
    /// retired ones whose last job ended.
    pub(super) fn retire_idle(&mut self, idle: Duration) -> Vec<(u64, i32)> {
        let now = Instant::now();
        let mut closing = Vec::new();
        let free = self.browsers.iter_mut();
        for browser in free.filter(|browser| browser.leases == 0 && !browser.closing) {
            browser.retired |= now.duration_since(browser.used) >= idle;
            browser.closing = browser.retired;
            closing.extend(browser.retired.then(|| browser.named()));
        }
        closing
    }

    /// How long until the next browser that runs no job has been idle for `idle`.
    pub(super) fn next_idle(&self, idle: Duration) -> Option<Duration> {
        let now = Instant::now();
        let free = (self.browsers.iter()).filter(|browser| browser.leases == 0 && !browser.closing);
        let due = free.filter_map(|browser| browser.used.checked_add(idle));
        due.map(|at| at.saturating_duration_since(now)).min()
    }

    /// The identity `key`, made when new; a new one past `most` replaces the one used longest
    /// ago.
    fn identity(&mut self, key: &str, most: usize) -> &mut Identity {
        if !self.identities.contains_key(key) && self.identities.len() >= most {
            self.forget_oldest();
        }
        let identity = self.identities.entry(key.to_owned());
        let identity = identity.or_insert_with(|| Identity {
            persona: None,
            cookies: Vec::new(),
            uses: 0,
            errors: 0.0,
            used: Instant::now(),
        });
        identity.used = Instant::now();
        identity
    }

    /// Forgets the identity used longest ago.
    fn forget_oldest(&mut self) {
        let oldest = self
            .identities
            .iter()
            .min_by_key(|(_, identity)| identity.used);
        if let Some(oldest) = oldest.map(|(oldest, _)| oldest.clone()) {
            self.identities.remove(&oldest);
        }
    }
}
