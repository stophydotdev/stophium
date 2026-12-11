//! The identities a pool's jobs name: the persona each shows, its cookies and its score.

use std::time::Instant;

use super::{Persona, Slot, State};
use crate::cookies::Cookie;
use crate::failure::{Code, Failure, Result};
use crate::identity::random_seed;
use crate::launch::Launch;
use crate::pool::Options;

/// How much a good job takes off its identity's error score, as in Crawlee.
const GOOD: f64 = 0.5;

/// What the jobs under one name share. They run one at a time.
pub(super) struct Identity {
    /// The persona of its browsers, once its first job took one.
    pub(super) persona: Option<Persona>,
    pub(super) cookies: Vec<Cookie>,
    uses: u32,
    errors: f64,
    pub(super) used: Instant,
    /// Whether a job of it runs now.
    pub(super) leased: bool,
}

/// How the job in `slot` went, and the cookies it left when its browser could still say.
pub(in crate::pool) struct Ended<'a> {
    pub(in crate::pool) slot: &'a Slot,
    pub(in crate::pool) bad: bool,
    /// Whether its context did not close: its browser is gone or failed to close it.
    pub(in crate::pool) lost: bool,
    pub(in crate::pool) cookies: Option<Vec<Cookie>>,
}

impl State {
    /// The persona the identity `key` shows, once one of its jobs took one.
    pub(super) fn shown(&self, key: &str) -> Option<Persona> {
        self.identities.get(key)?.persona.clone()
    }

    /// The persona of a new browser for `key`: its identity's, or else a random seed, a device
    /// picked with it from `launch`, and the next proxy.
    pub(in crate::pool) fn persona(
        &mut self,
        key: &str,
        options: &Options,
        launch: &Launch,
    ) -> Result<Persona> {
        if let Some(persona) = self.shown(key) {
            return Ok(persona);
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

    /// Ends the job of `key` in `slot`: frees its room and, while the identity still shows the
    /// slot's persona, keeps its cookies and scores it. An identity past a limit retires with
    /// the browsers that show it.
    pub(in crate::pool) fn end(&mut self, key: &str, ended: Ended<'_>, options: &Options) {
        let slot = ended.slot;
        self.leave(key, slot, ended.lost);
        self.trim(options.identities);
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
            self.retire(&slot.persona);
        }
    }

    /// Retires `persona` for every identity that shows it: the browsers that show it close once
    /// their jobs end, one starting with it closes as it starts, and each such identity starts
    /// over, with no persona, cookies or score, on its next job. Jobs running now go on.
    fn retire(&mut self, persona: &Persona) {
        for browser in (self.browsers.iter_mut()).filter(|browser| browser.persona == *persona) {
            browser.retired = true;
        }
        if let Some((starting, retired)) = &mut self.launching {
            *retired |= starting == persona;
        }
        let shows = |identity: &&mut Identity| identity.persona.as_ref() == Some(persona);
        for identity in self.identities.values_mut().filter(shows) {
            *identity = Identity {
                leased: identity.leased,
                ..Identity::new()
            };
        }
    }

    /// Forgets the identities used longest ago that run no job while more than `most` are kept.
    pub(in crate::pool) fn trim(&mut self, most: usize) {
        let idle = (self.identities.iter()).filter(|(_, identity)| !identity.leased);
        let mut idle: Vec<(Instant, String)> = idle
            .map(|(key, identity)| (identity.used, key.clone()))
            .collect();
        idle.sort_unstable();
        let over = self.identities.len().saturating_sub(most);
        for (_, key) in idle.into_iter().take(over) {
            self.identities.remove(&key);
        }
    }
}

impl Identity {
    pub(super) fn new() -> Self {
        Self {
            persona: None,
            cookies: Vec::new(),
            uses: 0,
            errors: 0.0,
            used: Instant::now(),
            leased: false,
        }
    }
}
