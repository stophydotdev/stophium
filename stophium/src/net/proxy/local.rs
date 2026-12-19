//! The relay one browser context's proxy runs through, served on threads of this process for
//! as long as the context lives.

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use rustix::process::geteuid;

use super::reach;
use super::relay::hand_off;
use super::traffic::Bytes;
use super::tunnel::Resolved;
use super::{Scheme, Upstream};
use crate::poll;

/// A SOCKS5 listener on 127.0.0.1 without a login, opening each connection through the
/// upstream with its login. Dropping it stops taking connections; open ones end with the
/// context's sockets.
pub(crate) struct Local {
    port: u16,
    stop: Arc<AtomicBool>,
    upstream: Arc<Resolved>,
}

impl Local {
    /// Listens for the context that will use `upstream`.
    pub(crate) fn start(upstream: &Upstream) -> Result<Self, String> {
        let failed = |error: std::io::Error| format!("proxy relay: {error}");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let upstream = Arc::new(Resolved::new(upstream.clone()));
        let ahead = Arc::clone(&upstream);
        thread::spawn(move || open_ahead(&ahead));
        let serving = Arc::clone(&upstream);
        thread::spawn(move || serve(&listener, &serving, &stopped));
        Ok(Self {
            port,
            stop,
            upstream,
        })
    }

    /// What the upstream carried for this relay so far.
    pub(crate) fn bytes(&self) -> Bytes {
        self.upstream.traffic.bytes()
    }

    /// Ends every tunnel still open, then returns what the upstream carried once each
    /// counted its last bytes, or once `grace` passed. Call it once the context closed:
    /// nothing it sends after counts.
    pub(crate) fn finish(&self, grace: Duration) -> Bytes {
        self.upstream.tunnels.cut();
        let traffic = &self.upstream.traffic;
        poll::until(grace, Duration::from_millis(10), || {
            (traffic.open() == 0).then_some(())
        });
        traffic.bytes()
    }

    /// Where the context finds the relay: SOCKS5 on 127.0.0.1, with no login.
    pub(crate) fn upstream(&self) -> Upstream {
        Upstream {
            scheme: Scheme::Socks5,
            host: Ipv4Addr::LOCALHOST.to_string(),
            port: self.port,
            login: None,
        }
    }
}

impl Drop for Local {
    /// Stops taking connections and ends every tunnel still open: the context is gone.
    fn drop(&mut self) {
        self.upstream.tunnels.cut();
        self.stop.store(true, Ordering::SeqCst);
        TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).ok();
    }
}

/// Opens a socket to the upstream for the context's first tunnel, while the browser still
/// makes the context.
fn open_ahead(resolved: &Resolved) {
    let upstream = &resolved.upstream;
    if let Ok(stream) = reach::connect(&upstream.host, upstream.port) {
        resolved.ahead.keep(stream);
    }
}

/// Relays each client until `stop` is set, each on its own thread.
fn serve(listener: &TcpListener, upstream: &Arc<Resolved>, stop: &AtomicBool) {
    let user = geteuid().as_raw();
    for client in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Ok(client) = client {
            hand_off(client, upstream, user);
        }
    }
}

#[cfg(test)]
mod tests;
