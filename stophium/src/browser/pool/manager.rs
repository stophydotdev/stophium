//! What the pool keeps: started browsers, and when one is spent.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::browser::launch::{self, Options};
use crate::failure::{Code, Failure};

/// Starts browsers with one set of options, and tells r2d2 when one should go.
pub(crate) struct Manager {
    pub(crate) options: Options,
    pub(crate) retire_after: u64,
    /// Counts every browser started.
    pub(crate) started: Arc<AtomicU64>,
}

/// A browser the pool lends out, and how many reads it served.
pub(crate) struct Pooled {
    pub(crate) process: launch::Browser,
    pub(crate) reads: u64,
    /// Set when a read lost the browser's connection, so it goes even if its process lives.
    pub(crate) lost: bool,
}

impl r2d2::ManageConnection for Manager {
    type Connection = Pooled;
    type Error = Failure;

    fn connect(&self) -> Result<Pooled, Failure> {
        let process = launch::start(&self.options, true, &AtomicBool::new(false))
            .map_err(|message| Failure::new(Code::Launch, message))?;
        self.started.fetch_add(1, Ordering::SeqCst);
        Ok(Pooled {
            process,
            reads: 0,
            lost: false,
        })
    }

    fn is_valid(&self, pooled: &mut Pooled) -> Result<(), Failure> {
        if self.has_broken(pooled) {
            return Err(Failure::new(Code::Connection, "the pooled browser is gone"));
        }
        Ok(())
    }

    fn has_broken(&self, pooled: &mut Pooled) -> bool {
        pooled.lost || pooled.reads >= self.retire_after || !pooled.process.running()
    }
}
