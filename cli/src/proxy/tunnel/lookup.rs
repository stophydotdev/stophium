//! The upstream proxy's addresses, looked up once for every connection of a relay.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::proxy::Upstream;

/// How often a connection waiting for the upstream's lookup checks that its relay still runs.
const LOOKUP_POLL: Duration = Duration::from_millis(20);

/// How long the upstream's addresses are kept before its name is looked up again.
const ADDRESSES_KEPT: Duration = Duration::from_secs(30);

/// The upstream and its addresses, looked up once for every connection: a lookup through the
/// system's resolver takes about a millisecond. They are kept for [`ADDRESSES_KEPT`], and
/// forgotten when none of them answers.
pub(crate) struct Resolved {
    pub(crate) upstream: Upstream,
    addresses: Mutex<Addresses>,
}

/// The upstream's addresses, as far as they are known.
#[derive(Default)]
enum Addresses {
    #[default]
    Unknown,
    /// Found at the instant.
    Kept(Instant, Vec<SocketAddr>),
    /// The lookup that runs now, on a thread that sends what it found.
    Looking(Receiver<io::Result<Vec<SocketAddr>>>),
}

impl Resolved {
    pub(crate) fn new(upstream: Upstream) -> Self {
        let addresses = Mutex::default();
        Self {
            upstream,
            addresses,
        }
    }

    /// The kept addresses, or new ones looked up by `deadline`. One lookup runs at a time, on
    /// a thread holding nothing but the name and port, and every connection that comes
    /// meanwhile waits for it, until `deadline` or until its relay `stopped`. The system's
    /// resolver cannot be cancelled, so a lookup nobody waits for any more ends by itself,
    /// even after the relay stopped, holding no socket or login; the next connection takes
    /// what it found.
    pub(super) fn addresses(
        &self,
        deadline: Instant,
        stopped: impl Fn() -> bool,
    ) -> io::Result<Vec<SocketAddr>> {
        let left = deadline.saturating_duration_since(Instant::now());
        let stop = || io::Error::new(io::ErrorKind::Interrupted, "the relay stopped");
        let looked = crate::poll::until(left, LOOKUP_POLL, || {
            let stopped = stopped().then(|| Err(stop()));
            stopped.or_else(|| self.look_up())
        });
        let late = || {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{}: no address in time", self.upstream.host),
            )
        };
        looked.unwrap_or_else(|| Err(late()))
    }

    /// The kept addresses, or what the running lookup found, starting one when none runs;
    /// `None` while it runs.
    fn look_up(&self) -> Option<io::Result<Vec<SocketAddr>>> {
        let mut addresses = self.lock();
        match &*addresses {
            Addresses::Kept(found, kept) if found.elapsed() < ADDRESSES_KEPT => {
                return Some(Ok(kept.clone()));
            }
            Addresses::Looking(lookup) => {
                let found = match lookup.try_recv() {
                    Err(TryRecvError::Empty) => return None,
                    Ok(found) => found,
                    Err(TryRecvError::Disconnected) => Err(io::Error::other("the lookup failed")),
                };
                *addresses = match &found {
                    Ok(found) => Addresses::Kept(Instant::now(), found.clone()),
                    Err(_) => Addresses::Unknown,
                };
                return Some(found);
            }
            Addresses::Kept(..) | Addresses::Unknown => {}
        }
        let (host, port) = (self.upstream.host.clone(), self.upstream.port);
        let (send, lookup) = mpsc::channel();
        thread::spawn(move || {
            let found = (host.as_str(), port).to_socket_addrs();
            send.send(found.map(Iterator::collect)).ok();
        });
        *addresses = Addresses::Looking(lookup);
        None
    }

    /// Forgets the kept addresses, as none of them answered.
    pub(super) fn forget(&self) {
        let mut addresses = self.lock();
        if matches!(*addresses, Addresses::Kept(..)) {
            *addresses = Addresses::Unknown;
        }
    }

    #[cfg(test)]
    pub(super) fn forgotten(&self) -> bool {
        matches!(*self.lock(), Addresses::Unknown)
    }

    fn lock(&self) -> MutexGuard<'_, Addresses> {
        self.addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}
