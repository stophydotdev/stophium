//! Opening a tunnel through the upstream proxy, with its login, for one connection.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::proxy::{Login, Scheme, Upstream, authority};

/// How long reaching the upstream and its handshake may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

/// The longest reply head stophium reads from an HTTP proxy.
const MAX_HEAD: usize = 16 * 1024;

/// A connection to `host:port` through `upstream`, ready for the client's bytes. Only the
/// handshake is sent: no `User-Agent` or other header beyond `Host` and the login.
pub(crate) fn open(upstream: &Upstream, host: &str, port: u16) -> io::Result<TcpStream> {
    let no_address = format!("{}: no address", upstream.host);
    let mut stream = Err(io::Error::new(io::ErrorKind::NotFound, no_address));
    for address in (upstream.host.as_str(), upstream.port).to_socket_addrs()? {
        stream = TcpStream::connect_timeout(&address, HANDSHAKE_TIMEOUT);
        if stream.is_ok() {
            break;
        }
    }
    let mut stream = stream?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let login = upstream.login.as_ref();
    match upstream.scheme {
        Scheme::Http => http_connect(&mut stream, login, &authority(host, port))?,
        Scheme::Socks5 => socks5_connect(&mut stream, login, host, port)?,
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// Asks for the tunnel, then reads the reply up to its blank line one byte at a time, so no
/// byte of the tunnel is consumed.
fn http_connect(stream: &mut TcpStream, login: Option<&Login>, target: &str) -> io::Result<()> {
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
    stream: &mut TcpStream,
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
    use std::io::{Read, Write};

    use crate::fakes::{Origin, Proxy};
    use crate::proxy::Upstream;

    fn fetch(proxy: &Proxy, password: &str) -> std::io::Result<String> {
        let upstream = Upstream::parse(&proxy.url("user", password)).unwrap();
        let mut tunnel = super::open(&upstream, "shop.test", 80)?;
        tunnel.write_all(b"GET /page HTTP/1.1\r\nHost: shop.test\r\n\r\n")?;
        let mut reply = String::new();
        tunnel.read_to_string(&mut reply).map(|_| reply)
    }

    #[test]
    fn a_tunnel_reaches_the_site_through_both_kinds_of_proxy_with_the_login() {
        let origin = Origin::start();
        for proxy in [Proxy::http(origin.address), Proxy::socks5(origin.address)] {
            let reply = fetch(&proxy, "p@ss").unwrap();
            assert!(
                reply.starts_with("HTTP/1.1 200") && reply.contains("<title>"),
                "{reply}"
            );
            assert_eq!(proxy.targets(), ["shop.test:80"]);
            assert!(fetch(&proxy, "wrong").is_err());
        }
    }
}
