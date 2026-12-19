//! The local site and the logged-in proxy in front of it. The proxy wants `bench:secret` and
//! sends every tunnel to the site, except tunnels to the real hosts it was told of, which go
//! out to the internet.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

use crate::pages;

/// `Proxy-Authorization` for `bench:secret`.
const LOGIN: &str = "Basic YmVuY2g6c2VjcmV0";

/// The proxy URL a context takes, login included.
pub(crate) fn proxy_url(address: SocketAddr) -> String {
    format!("http://bench:secret@{address}")
}

/// Serves the local pages on a free port.
pub(crate) fn origin() -> io::Result<SocketAddr> {
    listen(|stream| serve(stream).ok())
}

/// Starts the proxy in front of `origin`; tunnels to a host in `real` go to that host.
pub(crate) fn proxy(origin: SocketAddr, real: Vec<String>) -> io::Result<SocketAddr> {
    let real = Arc::new(real);
    listen(move |stream| tunnel(stream, origin, &real).ok())
}

fn listen(
    handle: impl Fn(TcpStream) -> Option<()> + Send + Sync + Clone + 'static,
) -> io::Result<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let handle = handle.clone();
            thread::spawn(move || handle(stream));
        }
    });
    Ok(address)
}

/// A request line and its headers, by lower-case name.
type Head = (String, Vec<(String, String)>);

/// The request line and headers, lower-cased header names.
fn head(reader: &mut impl BufRead) -> io::Result<Option<Head>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    Ok(Some((line.trim_end().to_owned(), headers)))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let found = headers.iter().find(|(key, _)| key == name);
    found.map(|(_, value)| value.as_str())
}

fn serve(stream: TcpStream) -> io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    while let Some((line, headers)) = head(&mut reader)? {
        let path = line.split(' ').nth(1).unwrap_or("/");
        let host = header(&headers, "host").unwrap_or("light.test");
        let page = pages::page(host, path);
        let length = page.body.len();
        let range = header(&headers, "range").and_then(|range| span(range, length));
        let (status, reason, body) = match range {
            Some((first, last)) => (
                206,
                "Partial",
                page.body.get(first..=last).unwrap_or_default(),
            ),
            None if page.status == 200 => (200, "OK", page.body.as_slice()),
            None => (page.status, "Forbidden", page.body.as_slice()),
        };
        let place = range.map_or_else(String::new, |(first, last)| {
            format!("Content-Range: bytes {first}-{last}/{length}\r\n")
        });
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}{place}\
             Accept-Ranges: bytes\r\nCache-Control: no-store\r\n\r\n",
            page.kind,
            body.len(),
            page.headers
        );
        writer.write_all(response.as_bytes())?;
        writer.write_all(body)?;
    }
    Ok(())
}

/// The first and last byte a `Range: bytes=first-[last]` header asks for, within `length`.
fn span(range: &str, length: usize) -> Option<(usize, usize)> {
    let (first, last) = range.strip_prefix("bytes=")?.split_once('-')?;
    let first: usize = first.parse().ok()?;
    let last = last
        .parse()
        .unwrap_or(usize::MAX)
        .min(length.checked_sub(1)?);
    (first <= last).then_some((first, last))
}

fn tunnel(stream: TcpStream, origin: SocketAddr, real: &[String]) -> io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let Some((line, headers)) = head(&mut reader)? else {
        return Ok(());
    };
    if header(&headers, "proxy-authorization") != Some(LOGIN) {
        writer.write_all(b"HTTP/1.1 407 Login\r\nProxy-Authenticate: Basic\r\n\r\n")?;
        return Ok(());
    }
    let target = line.split(' ').nth(1).unwrap_or_default();
    let host = target.rsplit_once(':').map_or(target, |(host, _)| host);
    let upstream = if real.iter().any(|real| real == host) {
        TcpStream::connect(target)?
    } else {
        TcpStream::connect(origin)?
    };
    writer.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
    let buffered = reader.buffer().to_vec();
    let mut client = reader.into_inner();
    let (mut to_client, mut from_client) = (upstream.try_clone()?, upstream);
    from_client.write_all(&buffered)?;
    let mut back = client.try_clone()?;
    let copier = thread::spawn(move || {
        io::copy(&mut to_client, &mut back).ok();
        back.shutdown(std::net::Shutdown::Both).ok();
    });
    io::copy(&mut client, &mut from_client).ok();
    from_client.shutdown(std::net::Shutdown::Both).ok();
    copier.join().ok();
    Ok(())
}
