//! Both ways of a tunnel on one thread, each through a pipe in the kernel, so the bytes never
//! pass through this process.

use std::io;
use std::net::{Shutdown, TcpStream};
use std::os::fd::OwnedFd;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::pipe::{PipeFlags, SpliceFlags, pipe_with, splice};

use super::super::relay::IDLE_TIMEOUT;
use super::super::traffic::Traffic;

/// The most one splice moves: a pipe's default capacity.
const SPLICED: usize = 64 * 1024;

/// Splices never wait: `poll` waits for whichever socket either way needs.
const FLAGS: SpliceFlags = SpliceFlags::MOVE.union(SpliceFlags::NONBLOCK);

/// A socket a way waits for, and whether to read from it or write to it.
type Wait<'a> = Option<(&'a TcpStream, PollFlags)>;

/// One way of a tunnel: what `from` sent, `held` bytes of which wait in the pipe for `to`.
struct Way<'a> {
    count: &'a dyn Fn(usize),
    from: &'a TcpStream,
    to: &'a TcpStream,
    out: OwnedFd,
    into: OwnedFd,
    held: usize,
    ended: bool,
    done: bool,
}

impl<'a> Way<'a> {
    fn new(from: &'a TcpStream, to: &'a TcpStream, count: &'a dyn Fn(usize)) -> io::Result<Self> {
        let (out, into) = pipe_with(PipeFlags::CLOEXEC)?;
        let (held, ended, done) = (0, false, false);
        Ok(Self {
            count,
            from,
            to,
            out,
            into,
            held,
            ended,
            done,
        })
    }

    /// Moves what it can without waiting; the socket it waits for then, or `None` once it
    /// is done.
    fn advance(&mut self) -> rustix::io::Result<Wait<'a>> {
        let mut wait = None;
        while !self.done && wait.is_none() {
            wait = match (self.held, self.ended) {
                (0, true) => self.end(),
                (0, false) => self.fill()?,
                _ => self.drain()?,
            };
        }
        Ok(wait)
    }

    /// Splices what `from` has into the pipe; marks the way ended at its end.
    fn fill(&mut self) -> rustix::io::Result<Wait<'a>> {
        match splice(self.from, None, &self.into, None, SPLICED, FLAGS) {
            Ok(0) => self.ended = true,
            Ok(moved) => {
                (self.count)(moved);
                self.held = moved;
            }
            Err(Errno::AGAIN) => return Ok(Some((self.from, PollFlags::IN))),
            Err(Errno::INTR) => (),
            Err(error) => return Err(error),
        }
        Ok(None)
    }

    /// Splices what the pipe holds on to `to`.
    fn drain(&mut self) -> rustix::io::Result<Wait<'a>> {
        match splice(&self.out, None, self.to, None, self.held, FLAGS) {
            Ok(sent) => self.held -= sent,
            Err(Errno::AGAIN) => return Ok(Some((self.to, PollFlags::OUT))),
            Err(Errno::INTR) => (),
            Err(error) => return Err(error),
        }
        Ok(None)
    }

    /// Ends both sides of the way: the tunnel idled past [`IDLE_TIMEOUT`].
    fn cut(&mut self) {
        self.from.shutdown(Shutdown::Both).ok();
        self.to.shutdown(Shutdown::Both).ok();
    }

    /// Ends `to`'s side: `from` ended, or the way failed.
    fn end(&mut self) -> Wait<'a> {
        self.to.shutdown(Shutdown::Write).ok();
        (self.done, self.held) = (true, 0);
        None
    }
}

/// Moves both ways until each is done, passing each end-of-stream along. `Ok(false)` when
/// this kernel cannot splice these sockets, before anything moved; they are blocking again.
pub(super) fn both(client: &TcpStream, site: &TcpStream, traffic: &Traffic) -> io::Result<bool> {
    let blocking = |on: bool| {
        [client, site]
            .iter()
            .try_for_each(|s| s.set_nonblocking(!on))
    };
    blocking(false)?;
    let (sent, received) = (|bytes| traffic.sent(bytes), |bytes| traffic.received(bytes));
    let mut ways = [
        Way::new(client, site, &sent)?,
        Way::new(site, client, &received)?,
    ];
    let idle = Timespec {
        tv_sec: i64::try_from(IDLE_TIMEOUT.as_secs()).unwrap_or(i64::MAX),
        tv_nsec: 0,
    };
    let Some(mut waits) = advance(&mut ways, true) else {
        return blocking(true).map(|()| false);
    };
    while !waits.is_empty() {
        let mut ready: Vec<_> = waits
            .iter()
            .map(|&(socket, how)| PollFd::new(socket, how))
            .collect();
        match poll(&mut ready, Some(&idle)) {
            Ok(0) => {
                ways.iter_mut().for_each(Way::cut);
                return Ok(true);
            }
            Ok(_) | Err(Errno::INTR) => (),
            Err(error) => return Err(error.into()),
        }
        waits = advance(&mut ways, false).unwrap_or_default();
    }
    Ok(true)
}

/// Advances both ways and returns the sockets they wait for, ending a way that failed.
/// `None` when the kernel cannot splice, on the `first` call.
fn advance<'a>(ways: &mut [Way<'a>; 2], first: bool) -> Option<Vec<(&'a TcpStream, PollFlags)>> {
    let mut waits = Vec::with_capacity(2);
    for way in ways {
        match way.advance() {
            Ok(wait) => waits.extend(wait),
            Err(Errno::INVAL | Errno::NOSYS) if first => return None,
            Err(_) => waits.extend(way.end()),
        }
    }
    Some(waits)
}
