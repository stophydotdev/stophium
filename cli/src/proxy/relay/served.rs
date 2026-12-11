//! The relay on a thread of this process, for a program that uses stophium as a library, and
//! the connections it serves, which it ends when it stops.

use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use rustix::process::geteuid;

use super::{Relay, serve};
use crate::proxy::Upstream;

impl Relay {
    /// Serves on a thread of this process until the handle drops: a library host cannot
    /// start `stophium relay`.
    pub(crate) fn spawn(self) -> Served {
        let (local, open) = (self.local(), Arc::<Open>::default());
        let (serving, user) = (Arc::clone(&open), geteuid().as_raw());
        let thread = thread::spawn(move || serve(&self.listener, &self.upstream, user, &serving));
        Served {
            local,
            open,
            thread: Some(thread),
        }
    }
}

/// A relay this process serves on a thread of its own. Dropping it stops the relay: it shuts
/// down the sockets of every connection, which ends what each was waiting for, then waits for
/// its threads.
pub(crate) struct Served {
    /// Where Chromium finds it.
    pub(crate) local: Upstream,
    open: Arc<Open>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.open.stop();
        TcpStream::connect((Ipv4Addr::LOCALHOST, self.local.port)).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

/// The sockets of the connections a relay serves, until it stops.
#[derive(Default)]
pub(crate) struct Open(Mutex<Sockets>);

#[derive(Default)]
struct Sockets {
    stopped: bool,
    /// The number of the last connection.
    counted: u64,
    /// A clone of each socket a connection opened, by the connection's number.
    kept: Vec<(u64, TcpStream)>,
}

/// One connection a relay serves: what it keeps of its sockets until it ends.
pub(crate) struct Tracked {
    open: Arc<Open>,
    number: u64,
}

impl Open {
    fn sockets(&self) -> MutexGuard<'_, Sockets> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new connection.
    pub(crate) fn track(open: &Arc<Self>) -> Tracked {
        let mut sockets = open.sockets();
        sockets.counted += 1;
        let (open, number) = (Arc::clone(open), sockets.counted);
        Tracked { open, number }
    }

    pub(super) fn stopped(&self) -> bool {
        self.sockets().stopped
    }

    /// Shuts down every socket kept, and each one kept from now on.
    fn stop(&self) {
        let mut sockets = self.sockets();
        sockets.stopped = true;
        for (_, socket) in sockets.kept.drain(..) {
            socket.shutdown(Shutdown::Both).ok();
        }
    }
}

impl Tracked {
    /// Whether its relay stopped.
    pub(crate) fn stopped(&self) -> bool {
        self.open.stopped()
    }

    /// Keeps a clone of `socket` until the connection ends, then runs `start` with the relay
    /// unable to stop meanwhile, so a stop that comes after finds the socket and shuts it down.
    /// Once the relay stopped, shuts it down and fails instead.
    pub(crate) fn keep(
        &self,
        socket: &TcpStream,
        start: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let mut sockets = self.open.sockets();
        if sockets.stopped {
            socket.shutdown(Shutdown::Both).ok();
            return Err(io::Error::new(ErrorKind::Interrupted, "the relay stopped"));
        }
        sockets.kept.push((self.number, socket.try_clone()?));
        start()
    }
}

/// Forgets the connection's sockets as it ends.
impl Drop for Tracked {
    fn drop(&mut self) {
        let number = self.number;
        self.open.sockets().kept.retain(|(kept, _)| *kept != number);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    use crate::proxy::{Relay, Upstream};

    #[test]
    fn a_relay_that_stops_ends_a_connection_still_waiting_for_the_upstream() {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = upstream.local_addr().unwrap();
        let login = Upstream::parse(&format!("http://user:pw@{address}")).unwrap();
        let served = Relay::bind(&login).unwrap().spawn();
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, served.local.port)).unwrap();
        client.write_all(&[5, 1, 0]).unwrap();
        client.read_exact(&mut [0; 2]).unwrap();
        let target = [&[5, 1, 0, 3, 9][..], b"shop.test", &[0, 80]].concat();
        client.write_all(&target).unwrap();
        let (mut waiting, _) = upstream.accept().unwrap();
        waiting.read_exact(&mut [0; 8]).unwrap();
        let stopped = Instant::now();
        drop(served);
        waiting
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let ended = waiting.read_to_end(&mut Vec::new());
        assert!(ended.is_ok(), "the upstream half still waits: {ended:?}");
        assert!(stopped.elapsed() < Duration::from_secs(5));
    }
}
