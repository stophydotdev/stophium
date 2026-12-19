//! Opening a tunnel through the upstream proxy, with its login, for one connection.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::reach::{self, Ahead, Tunnels};
use super::traffic::{Counted, Traffic};
use super::{Login, Scheme, Upstream, authority};

/// How long reaching the upstream and its handshake may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

/// The longest reply head stophium reads from an HTTP proxy.
const MAX_HEAD: usize = 16 * 1024;

/// The upstream, the sockets to it, and what every connection through it carried.
pub(crate) struct Resolved {
    pub(crate) upstream: Upstream,
    /// A socket opened before the first tunnel asked for one.
    pub(crate) ahead: Ahead,
    /// The tunnels open now, which [`Tunnels::cut`] ends.
    pub(crate) tunnels: Tunnels,
    /// What every connection through the upstream carried.
    pub(crate) traffic: Traffic,
}

impl Resolved {
    pub(crate) fn new(upstream: Upstream) -> Self {
        Self {
            upstream,
            ahead: Ahead::default(),
            tunnels: Tunnels::default(),
            traffic: Traffic::default(),
        }
    }
}

/// A connection to `host:port` through the upstream, ready for the client's bytes. Only the
/// handshake is sent: no `User-Agent` or other header beyond `Host` and the login.
/// Returns too the tunnel's first bytes, when the proxy sent them with its reply.
pub(crate) fn open(resolved: &Resolved, host: &str, port: u16) -> io::Result<(TcpStream, Vec<u8>)> {
    let upstream = &resolved.upstream;
    let ahead = resolved.ahead.take();
    let mut stream = ahead.map_or_else(|| reach::connect(&upstream.host, upstream.port), Ok)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let login = upstream.login.as_ref();
    let mut counted = Counted {
        stream: &mut stream,
        traffic: &resolved.traffic,
    };
    let early = match upstream.scheme {
        Scheme::Http => http_connect(&mut counted, login, &authority(host, port))?,
        Scheme::Socks5 => {
            socks5_connect(&mut counted, login, host, port)?;
            Vec::new()
        }
    };
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    stream.set_nodelay(true)?;
    Ok((stream, early))
}

/// Asks for the tunnel, then reads the reply up to its blank line, a buffer at a time.
/// Returns the bytes read past it, the tunnel's first, which the client must get.
fn http_connect(
    stream: &mut (impl Read + Write),
    login: Option<&Login>,
    target: &str,
) -> io::Result<Vec<u8>> {
    let token = login.map(|login| STANDARD.encode(format!("{}:{}", login.user, login.password)));
    let authorization = token.map_or_else(String::new, |token| {
        format!("Proxy-Authorization: Basic {token}\r\n")
    });
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{authorization}\r\n");
    stream.write_all(request.as_bytes())?;
    let mut head = Vec::new();
    let mut buffer = [0; 4096];
    let end = loop {
        if let Some(end) = head.windows(4).position(|four| four == b"\r\n\r\n") {
            break end + 4;
        }
        if head.len() >= MAX_HEAD {
            return Err(io::Error::other("the proxy's reply has no end"));
        }
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.extend_from_slice(buffer.get(..read).unwrap_or_default());
    };
    let early = head.split_off(end);
    let head = String::from_utf8_lossy(&head);
    let status = head.lines().next().unwrap_or_default();
    let code = status.split(' ').nth(1).unwrap_or_default();
    if code.len() == 3 && code.starts_with('2') {
        Ok(early)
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
    io::copy(&mut Read::by_ref(stream).take(bound + 2), &mut io::sink())?;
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
    use std::io::{Cursor, Read, Write};

    use super::http_connect;

    /// A proxy that answers with `reply` and keeps what it was sent.
    struct Answering(Cursor<Vec<u8>>, Vec<u8>);

    impl Read for Answering {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(buffer)
        }
    }

    impl Write for Answering {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.1.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn bytes_the_proxy_sends_past_its_reply_go_on_to_the_client() {
        let reply = b"HTTP/1.1 200 Connection established\r\nVia: p\r\n\r\n\x16\x03early".to_vec();
        let mut proxy = Answering(Cursor::new(reply), Vec::new());
        let early = http_connect(&mut proxy, None, "site.test:443").unwrap();
        assert_eq!(early, b"\x16\x03early");
        assert!(proxy.1.starts_with(b"CONNECT site.test:443 HTTP/1.1\r\n"));
        let mut refused = Answering(Cursor::new(b"HTTP/1.1 407 No\r\n\r\n".to_vec()), Vec::new());
        assert!(http_connect(&mut refused, None, "site.test:443").is_err());
    }
}
