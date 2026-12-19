//! What the pool keeps: browsers that each run many contexts at once, and r2d2's slots on
//! them. A slot is one context's place on a browser. A browser takes new slots until it is
//! full or retiring, and stops once its last slot drops.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde_json::json;

use super::{memory, reaper};
use crate::browser::launch::{self, Options};
use crate::cdp::Connection;
use crate::failure::{Code, Failure};

/// How long a browser that a read timed out on may take to answer a DevTools call before it
/// counts as hung.
const PROBE: Duration = Duration::from_secs(2);

/// How long a browser may take to answer before a read takes a slot on it. A machine that
/// was suspended and resumed, as Fly suspends idle machines, may hold a browser whose
/// connection did not come back: it is replaced at once rather than failing the read.
const CHECKOUT_PROBE: Duration = Duration::from_millis(500);

/// How long a browser's measured memory is trusted before it is read again.
const MEMORY_FOR: Duration = Duration::from_secs(2);

/// Starts browsers with one set of options, puts slots on them, and tells r2d2 when a slot
/// should go.
pub(crate) struct Manager {
    pub(crate) options: Options,
    /// The most slots one browser holds.
    pub(crate) contexts: u32,
    pub(crate) retire_after: u64,
    pub(crate) retire_above: u64,
    /// Counts every browser started.
    pub(crate) started: Arc<AtomicU64>,
    /// Counts the browsers running now, across the pool.
    pub(crate) running: Arc<AtomicU32>,
    /// The browsers that may still take new slots.
    pub(crate) taking: Mutex<Vec<Weak<Running>>>,
    /// Held while a browser starts, so reads that arrive together share the browser one of
    /// them started, while reads that fit on a running browser need not wait for it.
    pub(crate) launching: Mutex<()>,
    /// When a browser last failed to start, and why, for the reads waiting on one.
    pub(crate) failed: Arc<Mutex<Option<(Instant, String)>>>,
}

/// A running browser and the slots on it.
pub(crate) struct Running {
    /// Taken when it stops, for [`reaper::reap`].
    process: Mutex<Option<launch::Browser>>,
    pub(crate) ws_url: String,
    pub(crate) group: i32,
    slots: AtomicU32,
    /// Contexts it served so far.
    pub(crate) served: AtomicU64,
    retiring: AtomicBool,
    /// Its PSS in bytes, and when that was read.
    memory: Mutex<Option<(Instant, u64)>>,
    /// The pool's count of browsers running, which it leaves when it stops.
    open: Arc<AtomicU32>,
}

/// One context's place on a browser, lent to one read at a time.
pub(crate) struct Pooled {
    pub(crate) browser: Arc<Running>,
    /// Set when a read lost the browser's connection, so the browser retires even if its
    /// process lives.
    pub(crate) lost: bool,
}

impl Running {
    fn alive(&self) -> bool {
        let mut process = self.process.lock().unwrap_or_else(PoisonError::into_inner);
        process.as_mut().is_some_and(launch::Browser::running)
    }

    /// PSS of every process of the browser, read at most every [`MEMORY_FOR`].
    fn memory(&self) -> u64 {
        let mut kept = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((read, bytes)) = *kept
            && read.elapsed() < MEMORY_FOR
        {
            return bytes;
        }
        let bytes = memory::group_pss(self.group);
        *kept = Some((Instant::now(), bytes));
        bytes
    }

    fn takes(&self, contexts: u32) -> bool {
        !self.retiring.load(Ordering::SeqCst) && self.slots.load(Ordering::SeqCst) < contexts
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
        let process = self
            .process
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(process) = process.take() {
            reaper::reap(process);
        }
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        self.browser.slots.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Manager {
    /// A slot on the fullest browser that still has room, so contexts pack into few browsers.
    fn place(&self, taking: &mut Vec<Weak<Running>>) -> Option<Pooled> {
        taking.retain(|browser| {
            browser
                .upgrade()
                .is_some_and(|browser| !browser.retiring.load(Ordering::SeqCst))
        });
        let room = taking
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|browser| browser.takes(self.contexts))
            .max_by_key(|browser| browser.slots.load(Ordering::SeqCst))?;
        room.slots.fetch_add(1, Ordering::SeqCst);
        Some(Pooled {
            browser: room,
            lost: false,
        })
    }

    /// Starts a browser with one slot taken. A failure is kept in [`Manager::failed`].
    fn start(&self) -> Result<Pooled, Failure> {
        let started = launch::start(&self.options, true, &AtomicBool::new(false));
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        *failed = started
            .as_ref()
            .err()
            .map(|why| (Instant::now(), why.clone()));
        drop(failed);
        let process = started.map_err(|message| Failure::new(Code::Launch, message))?;
        self.started.fetch_add(1, Ordering::SeqCst);
        self.running.fetch_add(1, Ordering::SeqCst);
        let browser = Arc::new(Running {
            ws_url: process.ws_url.clone(),
            group: process.pid().as_raw_nonzero().get(),
            process: Mutex::new(Some(process)),
            slots: AtomicU32::new(1),
            served: AtomicU64::new(0),
            retiring: AtomicBool::new(false),
            memory: Mutex::new(None),
            open: Arc::clone(&self.running),
        });
        let mut taking = self.taking.lock().unwrap_or_else(PoisonError::into_inner);
        taking.push(Arc::downgrade(&browser));
        Ok(Pooled {
            browser,
            lost: false,
        })
    }

    /// Whether the slot's browser should take no more contexts: it lost its connection,
    /// exited, served enough, or grew past the memory it may hold. A browser serves one read
    /// before its memory counts, as r2d2 checks a new slot too and a fresh browser over the
    /// limit would start one browser after another. Once spent it stays spent.
    fn spent(&self, pooled: &Pooled) -> bool {
        let browser = &pooled.browser;
        let served = browser.served.load(Ordering::SeqCst);
        let spent = pooled.lost
            || browser.retiring.load(Ordering::SeqCst)
            || served >= self.retire_after
            || (served > 0 && browser.memory() > self.retire_above)
            || !browser.alive();
        if spent {
            browser.retiring.store(true, Ordering::SeqCst);
        }
        spent
    }
}

/// Whether the browser at `ws_url` answers a DevTools call within [`PROBE`]. A read that
/// timed out on a slow page leaves its browser healthy; one on a hung browser does not.
pub(crate) fn answers(ws_url: &str) -> bool {
    answers_within(ws_url, PROBE)
}

fn answers_within(ws_url: &str, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    let Ok(mut connection) = Connection::open_until(ws_url, until) else {
        return false;
    };
    let method = "Browser.getVersion";
    let sent = connection.send(method, json!({}), None);
    let left = until.saturating_duration_since(Instant::now());
    sent.and_then(|id| connection.reply(id, method, left))
        .is_ok()
}

impl r2d2::ManageConnection for Manager {
    type Connection = Pooled;
    type Error = Failure;

    fn connect(&self) -> Result<Pooled, Failure> {
        let place = || {
            let mut taking = self.taking.lock().unwrap_or_else(PoisonError::into_inner);
            self.place(&mut taking)
        };
        if let Some(pooled) = place() {
            return Ok(pooled);
        }
        let _launching = self
            .launching
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        place().map_or_else(|| self.start(), Ok)
    }

    /// Whether a read may take this slot: its browser is not spent, and answers a DevTools
    /// call within [`CHECKOUT_PROBE`], about a millisecond when it is well.
    fn is_valid(&self, pooled: &mut Pooled) -> Result<(), Failure> {
        let answers = || answers_within(&pooled.browser.ws_url, CHECKOUT_PROBE);
        if self.spent(pooled) || !answers() {
            pooled.browser.retiring.store(true, Ordering::SeqCst);
            return Err(Failure::new(
                Code::Connection,
                "the pooled browser is spent",
            ));
        }
        Ok(())
    }

    fn has_broken(&self, pooled: &mut Pooled) -> bool {
        self.spent(pooled)
    }
}
