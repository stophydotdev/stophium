//! Admission: a read starts only once the machine has the memory for it.

use std::fs;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::failure::{Code, Failure, Result};

/// How often a waiting read looks at free memory again.
const RECHECK: Duration = Duration::from_millis(100);

/// How long a new read is counted at `per_read` before free memory is trusted to show it.
const WARM_UP: Duration = Duration::from_secs(5);

/// The memory reads take, and the memory left free for everything else.
pub(crate) struct Room {
    /// What one read is counted to need until its browser shows it.
    per_read: u64,
    /// What stays free for the rest of the machine.
    reserve: u64,
    reads: Mutex<Reads>,
    finished: Condvar,
}

/// Reads admitted and not yet finished, and when the ones still warming up started.
#[derive(Default)]
struct Reads {
    reading: u64,
    warming: Vec<Instant>,
}

/// A read's place, given back when it drops.
pub(crate) struct Admitted<'room>(&'room Room);

impl Room {
    pub(crate) fn new(per_read: u64, reserve: u64) -> Self {
        Self {
            per_read,
            reserve,
            reads: Mutex::new(Reads::default()),
            finished: Condvar::new(),
        }
    }

    /// Waits until free memory, less what warming reads will take, leaves `per_read` beyond the
    /// reserve, or fails at `until`. With no read running one always goes, so a pool on a full
    /// machine still makes progress.
    pub(crate) fn enter(&self, until: Instant) -> Result<Admitted<'_>> {
        let mut reads = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        while !self.admit(&mut reads) {
            let left = Some(until.saturating_duration_since(Instant::now()));
            let late = || Failure::new(Code::Timeout, "no memory for the read before its deadline");
            let left = left.filter(|left| !left.is_zero()).ok_or_else(late)?;
            let waited = self.finished.wait_timeout(reads, left.min(RECHECK));
            reads = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        Ok(Admitted(self))
    }

    fn admit(&self, reads: &mut Reads) -> bool {
        reads.warming.retain(|started| started.elapsed() < WARM_UP);
        let warming = u64::try_from(reads.warming.len()).unwrap_or(u64::MAX);
        let needed = self.per_read.saturating_mul(warming + 1);
        let free = available().unwrap_or(u64::MAX);
        let room = reads.reading == 0 || free >= self.reserve.saturating_add(needed);
        if room {
            reads.reading += 1;
            reads.warming.push(Instant::now());
        }
        room
    }

    /// Reads admitted and not yet finished.
    pub(crate) fn reading(&self) -> u64 {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .reading
    }
}

impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        let mut reads = self.0.reads.lock().unwrap_or_else(PoisonError::into_inner);
        reads.reading = reads.reading.saturating_sub(1);
        self.0.finished.notify_one();
    }
}

/// `MemAvailable` from `/proc/meminfo`, in bytes.
pub(crate) fn available() -> Option<u64> {
    let info = fs::read_to_string("/proc/meminfo").ok()?;
    let line = info
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?;
    let kb: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kb.checked_mul(1024)
}
