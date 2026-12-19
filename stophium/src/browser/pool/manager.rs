//! What the pool keeps: browsers that run many contexts at once, and r2d2's slots on them. A
//! slot is one context's place on a browser; a browser takes new slots until it is full,
//! retiring, or gone, and stops once its last slot drops.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::memory;
use crate::browser::launch::{self, Options};
use crate::failure::{Code, Failure};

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
    /// The browsers that still take new slots.
    pub(crate) taking: Mutex<Vec<Arc<Running>>>,
    /// Held while a browser starts, so slots r2d2 asks for at once fill it rather than each
    /// start one.
    pub(crate) starting: Mutex<()>,
}

/// A running browser and the slots on it.
pub(crate) struct Running {
    process: Mutex<launch::Browser>,
    pub(crate) ws_url: String,
    pub(crate) group: i32,
    slots: AtomicU32,
    /// Contexts it served so far.
    pub(crate) served: AtomicU64,
    retiring: AtomicBool,
    /// Its PSS in bytes, and when that was read.
    memory: Mutex<Option<(Instant, u64)>>,
    /// The pool's count of browsers running, which this one leaves when it stops.
    count: Arc<AtomicU32>,
}

/// One context's place on a browser, lent to one read at a time.
pub(crate) struct Pooled {
    pub(crate) browser: Arc<Running>,
    /// Set when a read lost the browser's connection, so it retires even if its process lives.
    pub(crate) lost: bool,
}

impl Running {
    fn alive(&self) -> bool {
        let mut process = self.process.lock().unwrap_or_else(PoisonError::into_inner);
        process.running()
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
}

impl Drop for Running {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        self.browser.slots.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Manager {
    /// The fullest browser that still has room, so contexts pack into few browsers.
    fn place(&self) -> Option<Pooled> {
        let mut taking = self.taking.lock().unwrap_or_else(PoisonError::into_inner);
        taking.retain(|browser| !browser.retiring.load(Ordering::SeqCst));
        let room = taking
            .iter()
            .filter(|browser| browser.slots.load(Ordering::SeqCst) < self.contexts)
            .max_by_key(|browser| browser.slots.load(Ordering::SeqCst))?;
        room.slots.fetch_add(1, Ordering::SeqCst);
        Some(Pooled {
            browser: Arc::clone(room),
            lost: false,
        })
    }

    fn start(&self) -> Result<Pooled, Failure> {
        let process = launch::start(&self.options, true, &AtomicBool::new(false))
            .map_err(|message| Failure::new(Code::Launch, message))?;
        self.started.fetch_add(1, Ordering::SeqCst);
        self.running.fetch_add(1, Ordering::SeqCst);
        let browser = Arc::new(Running {
            ws_url: process.ws_url.clone(),
            group: process.pid().as_raw_nonzero().get(),
            process: Mutex::new(process),
            slots: AtomicU32::new(1),
            served: AtomicU64::new(0),
            retiring: AtomicBool::new(false),
            memory: Mutex::new(None),
            count: Arc::clone(&self.running),
        });
        let mut taking = self.taking.lock().unwrap_or_else(PoisonError::into_inner);
        taking.push(Arc::clone(&browser));
        Ok(Pooled {
            browser,
            lost: false,
        })
    }

    /// Whether the slot's browser should take no more contexts: it lost its connection or
    /// exited, and, once a read gives the slot back, served enough or grew past the memory it
    /// may hold. A browser is not judged by its size on the way out, so one that starts above
    /// the limit still serves a read.
    fn spent(&self, pooled: &Pooled, returned: bool) -> bool {
        let browser = &pooled.browser;
        let worn = returned
            && (browser.served.load(Ordering::SeqCst) >= self.retire_after
                || browser.memory() > self.retire_above);
        let spent =
            pooled.lost || browser.retiring.load(Ordering::SeqCst) || worn || !browser.alive();
        if spent {
            browser.retiring.store(true, Ordering::SeqCst);
        }
        spent
    }
}

impl r2d2::ManageConnection for Manager {
    type Connection = Pooled;
    type Error = Failure;

    fn connect(&self) -> Result<Pooled, Failure> {
        if let Some(placed) = self.place() {
            return Ok(placed);
        }
        let _starting = self.starting.lock().unwrap_or_else(PoisonError::into_inner);
        self.place().map_or_else(|| self.start(), Ok)
    }

    fn is_valid(&self, pooled: &mut Pooled) -> Result<(), Failure> {
        if self.spent(pooled, false) {
            return Err(Failure::new(
                Code::Connection,
                "the pooled browser is spent",
            ));
        }
        Ok(())
    }

    fn has_broken(&self, pooled: &mut Pooled) -> bool {
        self.spent(pooled, true)
    }
}
