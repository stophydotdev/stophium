//! The relay one browser context's proxy runs through, served on threads of this process for
//! as long as the context lives.

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use rustix::process::geteuid;

use super::relay::relay;
use super::tunnel::Resolved;
use super::{Scheme, Upstream};

/// A SOCKS5 listener on 127.0.0.1 without a login, opening each connection through the
/// upstream with its login. Dropping it stops taking connections; open ones end with the
/// context's sockets.
pub(crate) struct Local {
    port: u16,
    stop: Arc<AtomicBool>,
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
        thread::spawn(move || serve(&listener, &upstream, &stopped));
        Ok(Self { port, stop })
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
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).ok();
    }
}

/// Relays each client until `stop` is set, each on its own thread.
fn serve(listener: &TcpListener, upstream: &Arc<Resolved>, stop: &AtomicBool) {
    let user = geteuid().as_raw();
    for client in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let upstream = Arc::clone(upstream);
        if let Ok(client) = client {
            thread::spawn(move || relay(client, &upstream, user));
        }
    }
}
