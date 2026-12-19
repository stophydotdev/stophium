//! The bytes a proxy carried for one browser context: what the relay sent the upstream and
//! got back, its handshake included, as a proxy that bills by the gigabyte counts them.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};

/// Bytes a proxy carried.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bytes {
    /// What went to the proxy: requests, uploads and handshakes.
    pub sent: u64,
    /// What came back from it.
    pub received: u64,
}

impl Bytes {
    /// Both ways together, as proxies bill them.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.sent.saturating_add(self.received)
    }
}

/// Counts bytes from the threads of every connection of one context.
#[derive(Debug, Default)]
pub(crate) struct Traffic {
    sent: AtomicU64,
    received: AtomicU64,
    open: AtomicU64,
}

impl Traffic {
    pub(crate) fn sent(&self, bytes: usize) {
        self.sent.fetch_add(as_u64(bytes), Ordering::Relaxed);
    }

    pub(crate) fn received(&self, bytes: usize) {
        self.received.fetch_add(as_u64(bytes), Ordering::Relaxed);
    }

    /// Counts one more connection open, unless `cap` are already; says whether it did.
    pub(crate) fn claim(&self, cap: u64) -> bool {
        let more = |open: u64| (open < cap).then_some(open + 1);
        self.open
            .try_update(Ordering::SeqCst, Ordering::SeqCst, more)
            .is_ok()
    }

    /// Counts a connection [`Traffic::claim`] counted as ended.
    pub(crate) fn release(&self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
    }

    /// Connections open now.
    pub(crate) fn open(&self) -> u64 {
        self.open.load(Ordering::SeqCst)
    }

    pub(crate) fn bytes(&self) -> Bytes {
        Bytes {
            sent: self.sent.load(Ordering::Relaxed),
            received: self.received.load(Ordering::Relaxed),
        }
    }
}

fn as_u64(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX)
}

/// A stream whose reads and writes count against `traffic`.
pub(crate) struct Counted<'a, S> {
    pub(crate) stream: &'a mut S,
    pub(crate) traffic: &'a Traffic,
}

impl<S: Read> Read for Counted<'_, S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.stream.read(buffer)?;
        self.traffic.received(read);
        Ok(read)
    }
}

impl<S: Write> Write for Counted<'_, S> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(buffer)?;
        self.traffic.sent(written);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
