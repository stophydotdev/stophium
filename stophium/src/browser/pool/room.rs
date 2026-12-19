//! Admission: a read starts only once the machine has a CPU slot and the memory for it.

use std::sync::{Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::memory::available;
use crate::failure::{Code, Failure, Result};

/// How often a waiting read looks at free memory again.
const RECHECK: Duration = Duration::from_millis(100);

/// How long a new read is counted at `per_read` before free memory is trusted to show it.
const WARM_UP: Duration = Duration::from_secs(5);

/// How many reads and session commands may run at once on this machine: a few per core, as
/// a page renders on the CPU, and only while memory is free beyond a reserve. A pool has one;
/// sessions on the same machine share it with [`Session::admitted_by`](crate::Session).
pub struct Admission {
    /// The most reads at once.
    slots: u64,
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
pub struct Admitted<'admission>(&'admission Admission);

impl Admission {
    /// Admission for `per_core` reads on each core this process may use, each counted to need
    /// `per_read` bytes while it starts, with `reserve` bytes kept free.
    #[must_use]
    pub fn new(per_core: u32, per_read: u64, reserve: u64) -> Self {
        Self::with_slots(u64::from(per_core.max(1)) * cores(), per_read, reserve)
    }

    /// Admission for `slots` reads at once.
    pub(crate) fn with_slots(slots: u64, per_read: u64, reserve: u64) -> Self {
        Self {
            slots: slots.max(1),
            per_read,
            reserve,
            reads: Mutex::new(Reads::default()),
            finished: Condvar::new(),
        }
    }

    /// Waits until a CPU slot is free and free memory, less what warming reads will take,
    /// leaves `per_read` beyond the reserve, or fails at `until`. With no read running one
    /// always goes, so a pool on a full machine still makes progress.
    pub(crate) fn enter(&self, until: Instant) -> Result<Admitted<'_>> {
        let mut reads = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        while !self.admit(&mut reads) {
            let left = Some(until.saturating_duration_since(Instant::now()));
            let full = reads.reading >= self.slots;
            let late = || late(full);
            let left = left.filter(|left| !left.is_zero()).ok_or_else(late)?;
            let waited = self.finished.wait_timeout(reads, left.min(RECHECK));
            reads = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        Ok(Admitted(self))
    }

    fn admit(&self, reads: &mut Reads) -> bool {
        if reads.reading >= self.slots {
            return false;
        }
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

    /// The most reads at once: cores times `per_core`. An edge that caps a machine's
    /// requests at this sheds the rest at once instead of letting them wait here.
    #[must_use]
    pub fn capacity(&self) -> u64 {
        self.slots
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

fn late(full: bool) -> Failure {
    let wanted = if full { "CPU slot" } else { "memory" };
    Failure::new(
        Code::Timeout,
        format!("no {wanted} for the read before its deadline"),
    )
}

/// The cores this process may use. On Linux the standard library counts the cgroup's
/// `cpu.max` quota and the CPU affinity mask, so a container or Fly Machine with one core
/// gets one.
fn cores() -> u64 {
    thread::available_parallelism().map_or(1, |cores| u64::try_from(cores.get()).unwrap_or(1))
}
