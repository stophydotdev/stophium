//! A pool of browsers for many reads at once: each read gets a fresh context on a browser the
//! pool lends it, and the pool retires a browser after enough reads or once it crashed.

mod manager;
mod room;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use manager::{Manager, Pooled};
use room::Room;

use crate::browser::{Browser, Context, Launch, Loaded};
use crate::failure::{Code, Failure, Result};
use crate::net::proxy::{Bytes, locale};
use crate::state::State;

/// How a pool starts and keeps its browsers.
#[derive(Debug, Clone)]
pub struct Settings {
    /// How each browser starts. A read's `device` and `country` replace its `device` and
    /// `locale`.
    pub launch: Launch,
    /// The most browsers for one device and country. Each serves one read at a time.
    pub browsers: u32,
    /// How many reads a browser serves before the pool replaces it.
    pub retire_after: u64,
    /// The memory one read is counted to need while it starts.
    pub per_read: u64,
    /// The memory left free for the rest of the machine: reads wait while less is free.
    pub reserve: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            launch: Launch::default(),
            browsers: 4,
            retire_after: 150,
            per_read: 512 << 20,
            reserve: 1 << 30,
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
    /// The ISO country of the proxy's exit, such as `DE`, which picks the browser's language.
    pub country: Option<String>,
    /// A device record to look like.
    pub device: Option<PathBuf>,
    /// The time zone; the proxy's exit picks it when `None`.
    pub timezone: Option<String>,
    /// How long the whole read may take, the wait for a browser and for memory included.
    pub deadline: Duration,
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
        }
    }
}

/// What a read returns.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The page, with any bot challenge on it.
    pub page: Loaded,
    /// The context's cookies and localStorage once the page loaded, for an HTTP client to reuse.
    pub state: State,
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

type Key = (Option<PathBuf>, Option<String>);

/// Browsers for many reads at once, kept per device and language.
pub struct Pool {
    settings: Settings,
    room: Room,
    browsers: Mutex<HashMap<Key, r2d2::Pool<Manager>>>,
    started: Arc<AtomicU64>,
}

impl Pool {
    /// A pool that starts no browser until a read needs one.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        let room = Room::new(settings.per_read, settings.reserve);
        Self {
            settings,
            room,
            browsers: Mutex::new(HashMap::new()),
            started: Arc::default(),
        }
    }

    /// Reads a page in a fresh context on a pooled browser, then closes the context. The read
    /// waits for memory and for a free browser within its deadline. A browser that dies during
    /// the read fails only that read; the pool starts another for the next.
    ///
    /// # Errors
    /// Returns an error if the deadline passes before memory or a browser is free, a browser
    /// cannot start, or the read itself fails.
    pub fn read(&self, read: &Read) -> Result<Outcome> {
        let until = Instant::now() + read.deadline;
        let _admitted = self.room.enter(until)?;
        let browsers = self.browsers(read)?;
        let left = until.saturating_duration_since(Instant::now());
        let mut pooled = browsers.get_timeout(left).map_err(|error| {
            Failure::new(
                Code::Timeout,
                format!("no browser free before the deadline: {error}"),
            )
        })?;
        pooled.reads += 1;
        let remaining = until.saturating_duration_since(Instant::now());
        let outcome = self.read_in(&pooled, read, remaining);
        if let Err(failure) = &outcome {
            pooled.lost =
                matches!(failure.code, Code::Connection | Code::Limit) || !pooled.process.running();
        }
        outcome
    }

    /// How many browsers the pool started and runs, and how many reads it serves now.
    #[must_use]
    pub fn status(&self) -> Status {
        let browsers = self.browsers.lock().unwrap_or_else(PoisonError::into_inner);
        Status {
            started: self.started.load(Ordering::SeqCst),
            open: browsers.values().map(|pool| pool.state().connections).sum(),
            reading: self.room.reading(),
        }
    }

    fn read_in(&self, pooled: &Pooled, read: &Read, left: Duration) -> Result<Outcome> {
        let browser = Browser::connect(&pooled.process, self.settings.launch.memory)?;
        let context = browser.context(Context {
            proxy: read.proxy.clone(),
            timezone: read.timezone.clone(),
            ..Context::default()
        })?;
        let page = context.read(&read.url, left)?;
        let state = context.state()?;
        let bytes = context.close();
        Ok(Outcome { page, state, bytes })
    }

    /// The browsers for the read's device and country, made the first time they are needed.
    fn browsers(&self, read: &Read) -> Result<r2d2::Pool<Manager>> {
        let language = read
            .country
            .as_deref()
            .map(|country| locale(&country.to_ascii_uppercase()));
        let key = (read.device.clone(), language);
        let mut browsers = self.browsers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pool) = browsers.get(&key) {
            return Ok(pool.clone());
        }
        let launch = Launch {
            device: key
                .0
                .clone()
                .or_else(|| self.settings.launch.device.clone()),
            locale: key
                .1
                .clone()
                .or_else(|| self.settings.launch.locale.clone()),
            ..self.settings.launch.clone()
        };
        let manager = Manager {
            options: launch.options()?,
            retire_after: self.settings.retire_after,
            started: Arc::clone(&self.started),
        };
        let pool = r2d2::Pool::builder()
            .max_size(self.settings.browsers.max(1))
            .min_idle(Some(0))
            .test_on_check_out(true)
            .build_unchecked(manager);
        browsers.insert(key, pool.clone());
        Ok(pool)
    }
}
