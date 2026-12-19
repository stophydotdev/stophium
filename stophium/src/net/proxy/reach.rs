//! Reaching the upstream proxy: its addresses, kept for every context of this process; a
//! socket opened ahead for a context's first tunnel; and the tunnels open now, which a
//! closing context cuts.

use std::collections::HashMap;
use std::io;
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long reaching the upstream may take.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// How long an upstream's addresses are kept before its name is looked up again.
const ADDRESSES_KEPT: Duration = Duration::from_secs(30);

/// How long a socket opened ahead is used: a proxy drops a connection that idles too long.
const AHEAD_KEPT: Duration = Duration::from_secs(5);

type Addresses = HashMap<(String, u16), (Instant, Vec<SocketAddr>)>;

/// Every upstream's addresses, looked up once for every context: a lookup through the
/// system's resolver takes about a millisecond, and every context of a pool often shares one
/// proxy host.
static ADDRESSES: LazyLock<Mutex<Addresses>> = LazyLock::new(Mutex::default);

/// A TCP connection to `host:port`, trying each of its addresses. Addresses none of which
/// answers are forgotten, so the next connection looks the name up again.
pub(crate) fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    let no_address = format!("{host}: no address");
    let mut stream = Err(io::Error::new(io::ErrorKind::NotFound, no_address));
    for address in addresses(host, port)? {
        stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT);
        if stream.is_ok() {
            break;
        }
    }
    if stream.is_err() {
        let mut kept = ADDRESSES.lock().unwrap_or_else(PoisonError::into_inner);
        kept.remove(&(host.to_owned(), port));
    }
    stream
}

/// The kept addresses, or new ones. Connections that come during a lookup wait for it.
fn addresses(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    let mut kept = ADDRESSES.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (host.to_owned(), port);
    if let Some((found, addresses)) = kept.get(&key)
        && found.elapsed() < ADDRESSES_KEPT
    {
        return Ok(addresses.clone());
    }
    let addresses: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    kept.insert(key, (Instant::now(), addresses.clone()));
    Ok(addresses)
}

/// A socket to the upstream opened before the context asks for its first tunnel, so that
/// tunnel skips the TCP handshake.
#[derive(Default)]
pub(crate) struct Ahead(Mutex<Option<(Instant, TcpStream)>>);

impl Ahead {
    /// Keeps `stream` for the next tunnel.
    pub(crate) fn keep(&self, stream: TcpStream) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), stream));
    }

    /// The socket kept, if one is and it is fresh enough to use.
    pub(crate) fn take(&self) -> Option<TcpStream> {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        kept.filter(|(opened, _)| opened.elapsed() < AHEAD_KEPT)
            .map(|(_, stream)| stream)
    }
}

/// The sockets of the tunnels open now, the browser's and the upstream's.
#[derive(Default)]
pub(crate) struct Tunnels {
    next: AtomicU64,
    open: Mutex<HashMap<u64, [TcpStream; 2]>>,
}

/// A tunnel's place in [`Tunnels`], given up when it drops.
pub(crate) struct Held<'a>(&'a Tunnels, u64);

impl Tunnels {
    /// Holds handles on a tunnel's two sockets until the guard drops, for [`Tunnels::cut`].
    pub(crate) fn hold(&self, client: &TcpStream, site: &TcpStream) -> io::Result<Held<'_>> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let handle = [client.try_clone()?, site.try_clone()?];
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.insert(id, handle);
        Ok(Held(self, id))
    }

    /// Ends every tunnel open now both ways, so its threads count their last bytes and stop.
    /// A tunnel cannot tell a browser that half-closed from one that went, so only the
    /// context, once closed, says its tunnels are done.
    pub(crate) fn cut(&self) {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        for socket in open.values().flatten() {
            socket.shutdown(Shutdown::Both).ok();
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut open = self.0.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.remove(&self.1);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};

    use super::{ADDRESSES, Tunnels, addresses, connect};

    #[test]
    fn an_upstreams_addresses_are_kept_until_none_of_them_answers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let found = addresses("localhost", port).unwrap();
        assert!(found.iter().any(|address| address.port() == port));
        assert_eq!(addresses("localhost", port).unwrap(), found);
        drop(listener);
        assert!(connect("localhost", port).is_err());
        let key = ("localhost".to_owned(), port);
        assert!(!ADDRESSES.lock().unwrap().contains_key(&key));
    }

    #[test]
    fn cutting_ends_every_held_tunnel_both_ways() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut far = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let near = listener.accept().unwrap().0;
        let tunnels = Tunnels::default();
        let held = tunnels.hold(&near, &near).unwrap();
        tunnels.cut();
        assert_eq!(far.read(&mut [0; 8]).unwrap(), 0);
        drop(held);
        assert!(tunnels.open.lock().unwrap().is_empty());
    }
}
