use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use rustix::process::geteuid;

use super::relay::relay;
use super::traffic::Bytes;
use super::tunnel::Resolved;
use super::{Scheme, Upstream};
use crate::poll;

pub(crate) struct Local {
    port: u16,
    stop: Arc<AtomicBool>,
    upstream: Arc<Resolved>,
}

impl Local {
    pub(crate) fn start(upstream: &Upstream) -> Result<Self, String> {
        let failed = |error: std::io::Error| format!("proxy relay: {error}");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let upstream = Arc::new(Resolved::new(upstream.clone()));
        let serving = Arc::clone(&upstream);
        thread::spawn(move || serve(&listener, &serving, &stopped));
        Ok(Self {
            port,
            stop,
            upstream,
        })
    }

    pub(crate) fn bytes(&self) -> Bytes {
        self.upstream.traffic.bytes()
    }

    pub(crate) fn finish(&self, grace: Duration) -> Bytes {
        let traffic = &self.upstream.traffic;
        poll::until(grace, Duration::from_millis(10), || {
            (traffic.open() == 0).then_some(())
        });
        traffic.bytes()
    }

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
