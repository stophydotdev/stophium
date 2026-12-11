//! Opening a tunnel through the upstream proxy, with its login, for one connection.

mod lookup;

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketFlags, SocketType, socket_with};

use super::relay::Tracked;
use super::{Login, Scheme, authority};
pub(crate) use lookup::Resolved;

/// How long looking the upstream up, reaching it and its handshake may take, all together.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// The longest reply head stophium reads from an HTTP proxy.
const MAX_HEAD: usize = 16 * 1024;

/// A connection to `host:port` through the upstream, ready for the client's bytes, within
/// [`HANDSHAKE_TIMEOUT`] in all. `tracked` keeps each socket from before it connects, so a
/// relay that stops ends any wait. Only the handshake is sent: no `User-Agent` or other header
/// beyond `Host` and the login.
pub(crate) fn open(
    resolved: &Resolved,
    host: &str,
    port: u16,
    tracked: &Tracked,
) -> io::Result<TcpStream> {
    let upstream = &resolved.upstream;
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let no_address = format!("{}: no address", upstream.host);
    let mut stream = Err(io::Error::new(io::ErrorKind::NotFound, no_address));
    for address in resolved.addresses(deadline, || tracked.stopped())? {
        stream = connect(&address, deadline, tracked);
        if stream.is_ok() || tracked.stopped() {
            break;
        }
    }
    if stream.is_err() {
        resolved.forget();
    }
    let stream = stream?;
    let login = upstream.login.as_ref();
    let mut bounded = Bounded(&stream, deadline);
    match upstream.scheme {
        Scheme::Http => http_connect(&mut bounded, login, &authority(host, port))?,
        Scheme::Socks5 => socks5_connect(&mut bounded, login, host, port)?,
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// A connection to `address`, made by `deadline`. Its socket is kept by `tracked` before it
/// connects, so the relay stopping shuts it down, which ends the wait at once.
fn connect(address: &SocketAddr, deadline: Instant, tracked: &Tracked) -> io::Result<TcpStream> {
    let family = if address.is_ipv4() {
        AddressFamily::INET
    } else {
        AddressFamily::INET6
    };
    let flags = SocketFlags::NONBLOCK | SocketFlags::CLOEXEC;
    let stream = TcpStream::from(socket_with(family, SocketType::STREAM, flags, None)?);
    tracked.keep(&stream)?;
    match rustix::net::connect(&stream, address) {
        Ok(()) | Err(Errno::INPROGRESS) => {}
        Err(error) => return Err(error.into()),
    }
    if tracked.stopped() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "the relay stopped",
        ));
    }
    loop {
        let wait = Timespec::try_from(left(deadline)?).map_err(io::Error::other)?;
        match poll(&mut [PollFd::new(&stream, PollFlags::OUT)], Some(&wait)) {
            Ok(0) | Err(Errno::INTR) => {}
            Ok(_) => break,
            Err(error) => return Err(error.into()),
        }
    }
    if let Some(error) = stream.take_error()? {
        return Err(error);
    }
    stream.peer_addr()?;
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// What is left until `deadline`; a `TimedOut` error once nothing is.
fn left(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    let late = || io::Error::new(io::ErrorKind::TimedOut, "the upstream took too long");
    (!left.is_zero()).then_some(left).ok_or_else(late)
}

/// The upstream's socket during the handshake: each read and write waits only for what is left
/// until the deadline.
struct Bounded<'a>(&'a TcpStream, Instant);

impl Read for Bounded<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.set_read_timeout(Some(left(self.1)?))?;
        (&mut &*self.0).read(bytes)
    }
}

impl Write for Bounded<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.set_write_timeout(Some(left(self.1)?))?;
        (&mut &*self.0).write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Asks for the tunnel, then reads the reply up to its blank line one byte at a time, so no
/// byte of the tunnel is consumed.
fn http_connect(
    stream: &mut (impl Read + Write),
    login: Option<&Login>,
    target: &str,
) -> io::Result<()> {
    let token = login.map(|login| STANDARD.encode(format!("{}:{}", login.user, login.password)));
    let authorization = token.map_or_else(String::new, |token| {
        format!("Proxy-Authorization: Basic {token}\r\n")
    });
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{authorization}\r\n");
    stream.write_all(request.as_bytes())?;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() == MAX_HEAD {
            return Err(io::Error::other("the proxy's reply has no end"));
        }
        let [byte] = read_array(stream)?;
        head.push(byte);
    }
    let head = String::from_utf8_lossy(&head);
    let status = head.lines().next().unwrap_or_default();
    let code = status.split(' ').nth(1).unwrap_or_default();
    if code.len() == 3 && code.starts_with('2') {
        Ok(())
    } else {
        Err(io::Error::other(format!("the proxy answered `{status}`")))
    }
}

/// RFC 1928, with the RFC 1929 user name and password for a login. An IP address goes as
/// itself, a name for the proxy to resolve.
fn socks5_connect(
    stream: &mut (impl Read + Write),
    login: Option<&Login>,
    host: &str,
    port: u16,
) -> io::Result<()> {
    let method = if login.is_some() { 2 } else { 0 };
    stream.write_all(&[5, 1, method])?;
    if read_array(stream)? != [5, method] {
        return Err(io::Error::other(
            "the SOCKS5 proxy refused the login method",
        ));
    }
    if let Some(login) = login {
        stream.write_all(&[vec![1], counted(&login.user)?, counted(&login.password)?].concat())?;
        let [_, status] = read_array(stream)?;
        if status != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the SOCKS5 proxy refused the user name and password",
            ));
        }
    }
    let address = match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => [&[1][..], &ip.octets()].concat(),
        Ok(IpAddr::V6(ip)) => [&[4][..], &ip.octets()].concat(),
        Err(_) => [vec![3], counted(host)?].concat(),
    };
    stream.write_all(&[&[5, 1, 0][..], &address, &port.to_be_bytes()].concat())?;
    let [_, reply, _, kind] = read_array(stream)?;
    if reply != 0 {
        let failed = format!("the SOCKS5 proxy could not connect (reply {reply})");
        return Err(io::Error::other(failed));
    }
    let bound = match kind {
        1 => 4,
        4 => 16,
        3 => u64::from(u8::from_be_bytes(read_array(stream)?)),
        _ => return Err(io::Error::other("the SOCKS5 proxy sent an unknown address")),
    };
    io::copy(&mut stream.take(bound + 2), &mut io::sink())?;
    Ok(())
}

/// `text` after its length in one byte, as SOCKS5 sends a name, a user or a password.
fn counted(text: &str) -> io::Result<Vec<u8>> {
    let length = u8::try_from(text.len());
    let length = length.map_err(|_| io::Error::other("longer than SOCKS5 allows"))?;
    Ok([&[length], text.as_bytes()].concat())
}

/// Reads exactly `N` bytes.
pub(crate) fn read_array<const N: usize>(stream: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::{Resolved, open};
    use crate::proxy::Upstream;
    use crate::proxy::relay::Open;

    #[test]
    fn the_upstreams_addresses_are_kept_until_none_of_them_answers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let upstream = Upstream::parse(&format!("http://localhost:{port}")).unwrap();
        let resolved = Resolved::new(upstream);
        let addresses = || {
            let deadline = Instant::now() + Duration::from_secs(5);
            resolved.addresses(deadline, || false).unwrap()
        };
        let found = addresses();
        assert!(found.iter().any(|address| address.port() == port));
        assert_eq!(addresses(), found);
        drop(listener);
        let tracked = Open::track(&Arc::default());
        assert!(open(&resolved, "site.test", 80, &tracked).is_err());
        assert!(resolved.forgotten());
    }
}
