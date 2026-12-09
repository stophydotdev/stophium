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
    let mut stream = connect(&upstream.host, upstream.port)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    match upstream.scheme {
        Scheme::Http => http_connect(&mut stream, upstream.login.as_ref(), host, port)?,
        Scheme::Socks5 => socks5_connect(&mut stream, upstream.login.as_ref(), host, port)?,
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, format!("{host}: no address"));
    for address in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, HANDSHAKE_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn http_connect(
    stream: &mut TcpStream,
    login: Option<&Login>,
    host: &str,
    port: u16,
) -> io::Result<()> {
    let target = authority(host, port);
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(login) = login {
        let token = STANDARD.encode(format!("{}:{}", login.user, login.password));
        request.push_str("Proxy-Authorization: Basic ");
        request.push_str(&token);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes())?;
    let head = read_head(stream)?;
    let status = head.lines().next().unwrap_or_default();
    let code = status.split(' ').nth(1).unwrap_or_default();
    if code.len() == 3 && code.starts_with('2') {
        Ok(())
    } else {
        Err(io::Error::other(format!("the proxy answered `{status}`")))
    }
}

/// Reads up to the blank line one byte at a time, so no byte of the tunnel is consumed.
fn read_head(stream: &mut TcpStream) -> io::Result<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() == MAX_HEAD {
            return Err(io::Error::other("the proxy's reply has no end"));
        }
        let [byte] = read_array(stream)?;
        head.push(byte);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn socks5_connect(
    stream: &mut TcpStream,
    login: Option<&Login>,
    host: &str,
    port: u16,
) -> io::Result<()> {
    let method = if login.is_some() { 2 } else { 0 };
    stream.write_all(&[5, 1, method])?;
    let [version, chosen] = read_array(stream)?;
    if version != 5 || chosen != method {
        return Err(io::Error::other(
            "the SOCKS5 proxy refused the login method",
        ));
    }
    if let Some(login) = login {
        stream.write_all(&socks5_login(login)?)?;
        let [_, status] = read_array(stream)?;
        if status != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the SOCKS5 proxy refused the user name and password",
            ));
        }
    }
    stream.write_all(&socks5_request(host, port)?)?;
    let [_, reply, _, kind] = read_array(stream)?;
    if reply != 0 {
        return Err(io::Error::other(format!(
            "the SOCKS5 proxy could not connect (reply {reply})"
        )));
    }
    let address = match kind {
        1 => 4,
        4 => 16,
        3 => u64::from(u8::from_be_bytes(read_array(stream)?)),
        _ => return Err(io::Error::other("the SOCKS5 proxy sent an unknown address")),
    };
    io::copy(&mut stream.take(address + 2), &mut io::sink())?;
    Ok(())
}

/// RFC 1929: version 1, then the user name and the password, each after its length.
fn socks5_login(login: &Login) -> io::Result<Vec<u8>> {
    let mut message = vec![1];
    for part in [&login.user, &login.password] {
        message.push(byte_length(part)?);
        message.extend_from_slice(part.as_bytes());
    }
    Ok(message)
}

/// RFC 1928 CONNECT: an IP address as itself, a name for the proxy to resolve.
fn socks5_request(host: &str, port: u16) -> io::Result<Vec<u8>> {
    let mut request = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.push(1);
            request.extend_from_slice(&ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            request.push(4);
            request.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            request.extend_from_slice(&[3, byte_length(host)?]);
            request.extend_from_slice(host.as_bytes());
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    Ok(request)
}

fn byte_length(text: &str) -> io::Result<u8> {
    u8::try_from(text.len()).map_err(|_| io::Error::other("longer than SOCKS5 allows"))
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

    use super::open;
    use crate::fakes;
    use crate::proxy::Upstream;

    fn fetch(proxy: &str) -> std::io::Result<String> {
        let upstream = Upstream::parse(proxy).unwrap();
        let mut tunnel = open(&upstream, "shop.test", 80)?;
        tunnel.write_all(b"GET /page HTTP/1.1\r\nHost: shop.test\r\n\r\n")?;
        let mut reply = String::new();
        tunnel.read_to_string(&mut reply)?;
        Ok(reply)
    }

    #[test]
    fn a_tunnel_reaches_the_site_through_both_kinds_of_proxy_with_the_login() {
        let origin = fakes::Origin::start();
        for proxy in [
            fakes::Proxy::http(origin.address),
            fakes::Proxy::socks5(origin.address),
        ] {
            let reply = fetch(&proxy.url("user", "p@ss")).unwrap();
            assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
            assert!(reply.contains("<title>"), "{reply}");
            assert_eq!(proxy.targets(), ["shop.test:80"]);
            assert!(fetch(&proxy.url("user", "wrong")).is_err());
        }
    }
}
