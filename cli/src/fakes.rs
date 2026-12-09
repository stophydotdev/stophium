//! Local stand-ins for upstream proxies and the site behind them, for tests.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rustix::process::geteuid;

use crate::exit::Lookup;
use crate::proxy::Upstream;
use crate::relay::{pipe, read_target, serve};
use crate::tunnel::read_array;

/// The login every fake proxy wants.
pub(crate) const USER: &str = "user";
pub(crate) const PASSWORD: &str = "p@ss";

/// What the fake exit lookup at `/geo.json` answers, shaped like `GeoJS`.
pub(crate) const EXIT: &str =
    r#"{"ip":"203.0.113.9","timezone":"Asia/Tokyo","country_code":"JP","city":"Tokyo"}"#;

/// Every other address serves this page. Its title becomes the time zone and language the
/// page sees.
const PAGE: &str = "<!doctype html><title>page</title><script>document.title = \
    Intl.DateTimeFormat().resolvedOptions().timeZone + ' ' + navigator.language</script>";

type Log = Arc<Mutex<Vec<String>>>;

/// The site behind every fake proxy, whatever name a client asked for.
pub(crate) struct Origin {
    pub(crate) address: SocketAddr,
    requests: Log,
}

impl Origin {
    pub(crate) fn start() -> Self {
        let requests = Log::default();
        let address = listen(Arc::clone(&requests), answer);
        Self { address, requests }
    }

    /// The head of every request the site answered, oldest first.
    pub(crate) fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// An upstream proxy that wants [`USER`] and [`PASSWORD`] and sends every tunnel to the
/// origin, noting the target the client asked for.
pub(crate) struct Proxy {
    scheme: &'static str,
    address: SocketAddr,
    targets: Log,
}

impl Proxy {
    /// HTTP CONNECT with `Proxy-Authorization: Basic`.
    pub(crate) fn http(origin: SocketAddr) -> Self {
        Self::start("http", origin, http_handshake)
    }

    /// SOCKS5 with RFC 1929 user name and password.
    pub(crate) fn socks5(origin: SocketAddr) -> Self {
        Self::start("socks5", origin, |client| {
            let [_, count] = read_array(client).ok()?;
            let mut methods = vec![0; usize::from(count)];
            std::io::Read::read_exact(client, &mut methods).ok()?;
            client.write_all(&[5, 2]).ok()?;
            let [_version] = read_array(client).ok()?;
            let user = read_field(client)?;
            let password = read_field(client)?;
            let accepted = user == USER && password == PASSWORD;
            client.write_all(&[1, u8::from(!accepted)]).ok()?;
            let (host, port) = read_target(client).ok().filter(|_| accepted)?;
            client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).ok()?;
            Some(format!("{host}:{port}"))
        })
    }

    fn start(
        scheme: &'static str,
        origin: SocketAddr,
        handshake: fn(&mut TcpStream) -> Option<String>,
    ) -> Self {
        let targets = Log::default();
        let address = listen(Arc::clone(&targets), move |client, targets| {
            forward(client, targets, origin, handshake);
        });
        Self {
            scheme,
            address,
            targets,
        }
    }

    /// The `--proxy` address with this login, percent-encoded.
    pub(crate) fn url(&self, user: &str, password: &str) -> String {
        let encode = |part| utf8_percent_encode(part, NON_ALPHANUMERIC).to_string();
        format!(
            "{}://{}:{}@{}",
            self.scheme,
            encode(user),
            encode(password),
            self.address
        )
    }

    /// Each tunnel target a client with the right login asked for, oldest first.
    pub(crate) fn targets(&self) -> Vec<String> {
        self.targets.lock().unwrap().clone()
    }
}

/// A relay on its own thread, as `stophium relay` runs it, in front of `upstream`. Returns
/// its `--proxy` address.
pub(crate) fn relay(upstream: &str) -> String {
    relay_for(upstream, geteuid().as_raw())
}

/// Like [`relay`], but serving only connections that the user `user` opened.
pub(crate) fn relay_for(upstream: &str, user: u32) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = Upstream::parse(upstream).unwrap();
    thread::spawn(move || serve(&listener, &upstream, user));
    format!("socks5://{address}")
}

/// Exit lookups at the fake origin's `/geo.json`, reached through the proxy as `geo.test`.
pub(crate) fn fake_lookup(cache: Option<PathBuf>) -> Lookup {
    Lookup {
        endpoint: "http://geo.test/geo.json".to_owned(),
        cache,
    }
}

fn listen(log: Log, handle: impl Fn(TcpStream, &Log) + Send + Sync + 'static) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let handle = Arc::new(handle);
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let (handle, log) = (Arc::clone(&handle), Arc::clone(&log));
            thread::spawn(move || handle(client, &log));
        }
    });
    address
}

fn answer(mut client: TcpStream, requests: &Log) {
    let head = read_head(&mut client);
    let (kind, body) = if head.starts_with("GET /geo.json ") {
        ("application/json", EXIT)
    } else {
        ("text/html", PAGE)
    };
    requests.lock().unwrap().push(head);
    write!(
        client,
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )
    .ok();
}

fn http_handshake(client: &mut TcpStream) -> Option<String> {
    let head = read_head(client);
    let target = head.strip_prefix("CONNECT ")?.split(' ').next()?.to_owned();
    let login = STANDARD.encode(format!("{USER}:{PASSWORD}"));
    let accepted = head.contains(&format!("\r\nProxy-Authorization: Basic {login}\r\n"));
    let reply = if accepted {
        "200 Connection established"
    } else {
        "407 Proxy Authentication Required"
    };
    client
        .write_all(format!("HTTP/1.1 {reply}\r\n\r\n").as_bytes())
        .ok()?;
    accepted.then_some(target)
}

fn forward(
    mut client: TcpStream,
    targets: &Log,
    origin: SocketAddr,
    handshake: fn(&mut TcpStream) -> Option<String>,
) {
    let Some(target) = handshake(&mut client) else {
        return;
    };
    targets.lock().unwrap().push(target);
    pipe(client, TcpStream::connect(origin).unwrap()).ok();
}

fn read_head(client: &mut TcpStream) -> String {
    let mut reader = BufReader::new(client);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") && reader.read_line(&mut head).is_ok_and(|read| read > 0) {}
    head
}

fn read_field(client: &mut TcpStream) -> Option<String> {
    let [length] = read_array(client).ok()?;
    let mut field = vec![0; usize::from(length)];
    std::io::Read::read_exact(client, &mut field).ok()?;
    String::from_utf8(field).ok()
}
