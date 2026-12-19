//! A pool of browsers for many reads at once: each read gets a fresh context on a browser
//! that runs several reads at once, and the pool retires a browser after enough reads, once
//! it grew too big, or once it crashed.

mod blocking;
mod manager;
mod memory;
mod reaper;
mod room;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// How long a read waits on r2d2 for a browser before it looks for a failed launch.
const LEND_STEP: Duration = Duration::from_secs(1);
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use manager::{Manager, Pooled};
pub use room::{Admission, Admitted};

use crate::browser::limit::{Budget, Limits, deadline_after};
use crate::browser::{Browser, Context, Launch, Loaded};
use crate::failure::{Code, Failure, Result};
use crate::net::proxy::{Bytes, locale, timezone};
use crate::state::State;

/// How a pool starts and keeps its browsers. By default every page blocks images, fonts and
/// media when the browser can, which stophium's Chromium can and stock Chromium cannot.
#[derive(Debug, Clone)]
pub struct Settings {
    /// How each browser starts. A read's `device` replaces its `device`. A `block` the
    /// browser cannot carry out fails the first read with `usage`.
    pub launch: Launch,
    /// Whether pages block images, fonts and media, which a read rarely needs, when the
    /// browser can. Stock Chromium cannot, and then loads them.
    pub block_heavy: bool,
    /// The most browsers for one device.
    pub browsers: u32,
    /// The most reads one browser runs at once, each in a context of its own. A browser that
    /// crashes fails every read it runs, so this bounds what one crash takes down.
    pub contexts: u32,
    /// The most reads at once per core this process may use. A page renders on the CPU, so
    /// past a few per core every read only gets slower.
    pub per_core: u32,
    /// How many reads a browser serves before the pool replaces it.
    pub retire_after: u64,
    /// The PSS in bytes past which a browser takes no new reads, and goes once its last read
    /// finished. Half the machine's memory, or its cgroup's limit, when `None`.
    pub retire_above: Option<u64>,
    /// The memory one read is counted to need while it starts.
    pub per_read: u64,
    /// The memory left free for the rest of the machine: reads wait while less is free.
    pub reserve: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            launch: Launch::default(),
            block_heavy: true,
            browsers: 4,
            contexts: 3,
            per_core: 3,
            retire_after: 150,
            retire_above: None,
            per_read: 128 << 20,
            reserve: 256 << 20,
        }
    }
}

/// One read: a page, through a proxy, looking like a device from a country.
#[derive(Debug, Clone)]
pub struct Read {
    /// The page to load.
    pub url: String,
    /// The proxy, login optional, as [`Context::proxy`] takes it.
    pub proxy: Option<String>,
    /// The ISO country of the proxy's exit, such as `DE`, which picks the context's language.
    pub country: Option<String>,
    /// A device record to look like.
    pub device: Option<PathBuf>,
    /// The time zone. `None` takes the zone of the capital of `country`, or, with no
    /// country either, the one the proxy's exit reports, looked up through the proxy.
    pub timezone: Option<String>,
    /// How long the whole read may take, the wait for a browser and for memory included.
    pub deadline: Duration,
    /// Whether the outcome carries the context's cookies and localStorage, read with the page.
    pub state: bool,
}

impl Default for Read {
    fn default() -> Self {
        Self {
            url: String::new(),
            proxy: None,
            country: None,
            device: None,
            timezone: None,
            deadline: Duration::from_secs(60),
            state: false,
        }
    }
}

/// What a read returns.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The page, with any bot challenge on it.
    pub page: Loaded,
    /// The context's cookies and localStorage once the page loaded, for an HTTP client to
    /// reuse, when [`Read::state`] asked for them.
    pub state: Option<State>,
    /// What the read's proxy carried until its context closed, as [`crate::BrowserContext::close`]
    /// counts it.
    pub bytes: Bytes,
}

/// How busy a pool is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// Browsers the pool started since it was made.
    pub started: u64,
    /// Browsers running now.
    pub open: u32,
    /// Reads admitted and not yet finished.
    pub reading: u64,
}

type Key = Option<PathBuf>;

/// Browsers for many reads at once, kept per device. Each browser runs up to
/// [`Settings::contexts`] reads at once, each in a context of its own with its own cookies,
/// cache, storage, proxy, language and time zone, so one browser serves reads from any
/// country.
pub struct Pool {
    settings: Settings,
    room: Admission,
    browsers: Mutex<HashMap<Key, r2d2::Pool<Manager>>>,
    started: Arc<AtomicU64>,
    running: Arc<AtomicU32>,
    /// When a browser last failed to start, and why.
    failed: Arc<Mutex<Option<(Instant, String)>>>,
}

impl Pool {
    /// A pool that starts no browser until a read needs one.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        let room = Admission::new(settings.per_core, settings.per_read, settings.reserve);
        Self {
            settings,
            room,
            browsers: Mutex::new(HashMap::new()),
            started: Arc::default(),
            running: Arc::default(),
            failed: Arc::default(),
        }
    }

    /// Reads a page in a fresh context on a pooled browser, then closes the context. The read
    /// waits for memory and for room on a browser within its deadline. A browser that dies
    /// during the read fails the reads it runs; the pool starts another for the next.
    ///
    /// # Errors
    /// Returns an error if the deadline passes before memory or a browser is free, a browser
    /// cannot start, or the read itself fails.
    pub fn read(&self, read: &Read) -> Result<Outcome> {
        let until = deadline_after(read.deadline)?;
        let _admitted = self.room.enter(until)?;
        let browsers = self.browsers(read)?;
        let mut pooled = self.lend(&browsers, until)?;
        pooled.browser.served.fetch_add(1, Ordering::SeqCst);
        let outcome = self.read_in(&pooled, read, until);
        if let Err(failure) = &outcome {
            pooled.lost = matches!(failure.code, Code::Connection | Code::Limit)
                || (failure.code == Code::Timeout && !manager::answers(&pooled.browser.ws_url));
        }
        outcome
    }

    /// A slot on one of `browsers` before `until`. Fails with `launch` as soon as a browser
    /// failed to start during the wait, rather than at the deadline: r2d2 keeps retrying with
    /// its own backoff, and a read that waits on it would only report a timeout.
    fn lend(
        &self,
        browsers: &r2d2::Pool<Manager>,
        until: Instant,
    ) -> Result<r2d2::PooledConnection<Manager>> {
        let asked = Instant::now();
        let step = || {
            until
                .saturating_duration_since(Instant::now())
                .min(LEND_STEP)
        };
        loop {
            match browsers.get_timeout(step()) {
                Ok(pooled) => return Ok(pooled),
                Err(error) => self.give_up(asked, until, &error)?,
            }
        }
    }

    /// Fails a read waiting since `asked` for a browser once one failed to start since, or
    /// once `until` is too near for another wait.
    fn give_up(&self, asked: Instant, until: Instant, error: &r2d2::Error) -> Result<()> {
        let failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, why)) = failed.as_ref().filter(|(at, _)| *at >= asked) {
            return Err(Failure::new(Code::Launch, why.clone()));
        }
        if until.saturating_duration_since(Instant::now()).is_zero() {
            let message = format!("no browser free before the deadline: {error}");
            return Err(Failure::new(Code::Timeout, message));
        }
        Ok(())
    }

    /// The most reads the pool runs at once, cores times [`Settings::per_core`].
    #[must_use]
    pub fn capacity(&self) -> u64 {
        self.room.capacity()
    }

    /// The pool's admission, for sessions on this machine to share with its reads.
    #[must_use]
    pub fn admission(&self) -> &Admission {
        &self.room
    }

    /// How many browsers the pool started and runs, and how many reads it serves now.
    #[must_use]
    pub fn status(&self) -> Status {
        Status {
            started: self.started.load(Ordering::SeqCst),
            open: self.running.load(Ordering::SeqCst),
            reading: self.room.reading(),
        }
    }

    /// Connects, makes the context and reads, all before `until`; then closes the context,
    /// which waits at most a couple of seconds for a hung browser.
    fn read_in(&self, pooled: &Pooled, read: &Read, until: Instant) -> Result<Outcome> {
        let running = &pooled.browser;
        let memory = self.settings.launch.memory;
        let browser = Browser::connect(&running.ws_url, running.group, memory, until)?;
        let left = || until.saturating_duration_since(Instant::now());
        let budget = Rc::new(Budget::default());
        let limits = Limits {
            time: Some(left()),
            ..Limits::default()
        };
        budget.begin(limits, running.group);
        browser.connection.clone().spend(budget);
        let country = read.country.as_deref().map(str::to_ascii_uppercase);
        let zone = country.as_deref().and_then(timezone).map(str::to_owned);
        let context = browser.context(Context {
            proxy: read.proxy.clone(),
            timezone: read.timezone.clone().or(zone),
            locale: country.as_deref().map(locale),
            ..Context::default()
        })?;
        let (page, state) = context.read_with(&read.url, left(), read.state)?;
        let bytes = context.close();
        Ok(Outcome { page, state, bytes })
    }

    /// The browsers for the read's device, made the first time they are needed.
    fn browsers(&self, read: &Read) -> Result<r2d2::Pool<Manager>> {
        let key = read.device.clone();
        let mut browsers = self.browsers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pool) = browsers.get(&key) {
            return Ok(pool.clone());
        }
        let launch = Launch {
            device: key.clone().or_else(|| self.settings.launch.device.clone()),
            ..self.settings.launch.clone()
        };
        let launch = blocking::with_blocking(launch, self.settings.block_heavy)?;
        let contexts = self.settings.contexts.max(1);
        let manager = Manager {
            options: launch.options()?,
            contexts,
            retire_after: self.settings.retire_after,
            retire_above: self
                .settings
                .retire_above
                .unwrap_or_else(|| memory::total() / 2),
            started: Arc::clone(&self.started),
            running: Arc::clone(&self.running),
            taking: Mutex::default(),
            launching: Mutex::default(),
            failed: Arc::clone(&self.failed),
        };
        let pool = r2d2::Pool::builder()
            .max_size(self.settings.browsers.max(1).saturating_mul(contexts))
            .min_idle(Some(0))
            .test_on_check_out(true)
            .build_unchecked(manager);
        browsers.insert(key, pool.clone());
        Ok(pool)
    }
}
