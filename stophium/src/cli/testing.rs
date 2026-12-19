//! A real session for browser tests, closed and removed when it is dropped, and a local web
//! server for pages that need real addresses.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::browser::identity::{Identity, random_seed};
use crate::browser::launch::Options;
use crate::cli::allow::Capability;
use crate::cli::batch::Line;
use crate::cli::commands::{self, Context, Output};
use crate::cli::scope::Scope;
use crate::cli::session::Store;
use crate::failure::Result;

/// A session named `test` whose browser runs the page a test gives it, kept in `dir`.
pub(crate) struct Session {
    pub(crate) context: Context,
    pub(crate) dir: PathBuf,
}

impl Session {
    /// A session whose browser the first `open` starts.
    pub(crate) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("stophium-test-{:016x}", random_seed()));
        let context = Context::new(Store::at(dir.join("sessions")), "test");
        Self { context, dir }
    }

    /// Starts a browser on `html`, served as a `data:` URL.
    pub(crate) fn open(html: &str) -> Self {
        let session = Self::new();
        session.goto(html);
        session
    }

    /// Starts a browser on `url` that allows `allowed`, as `open --allow` does.
    pub(crate) fn allowing(allowed: &[Capability], url: &str) -> Self {
        let session = Self::new();
        let options = Options {
            deny_downloads: !allowed.contains(&Capability::Downloads),
            allowed: allowed.to_vec(),
            ..options()
        };
        commands::open(&session.context, url, &options, Duration::ZERO).unwrap();
        session
    }

    pub(crate) fn goto(&self, html: &str) {
        open(&self.context, html);
    }

    /// A context for one more command on this session, as the command line makes for each.
    pub(crate) fn command(&self) -> Context {
        Context::new(self.context.store.clone(), &self.context.session)
    }

    pub(crate) fn scope(&self) -> Scope {
        Scope::open(&self.context).unwrap()
    }

    /// The value of `expression`, run in an isolated world of the tab's main frame.
    pub(crate) fn eval(&self, expression: &str) -> Value {
        let mut frame = self.scope().frame;
        let world = json!({"frameId": frame.place.id, "worldName": "test"});
        let world = frame.call("Page.createIsolatedWorld", world).unwrap();
        let run = json!({"expression": expression, "contextId": world["executionContextId"],
            "returnByValue": true, "awaitPromise": true});
        let reply = frame.call("Runtime.evaluate", run).unwrap();
        assert!(reply.get("exceptionDetails").is_none(), "{reply}");
        reply["result"]["value"].clone()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        commands::close(&self.context).ok();
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

/// Runs the command line `words` on `context` as `stophium` does, `--allow` checks included.
pub(crate) fn run(context: &Context, words: &[&str]) -> Result<Output> {
    let argv: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    Line::parse(&argv)?.run(context, context.held.clone(), context.observe)
}

/// Opens `html`, served as a `data:` URL, as `open` does in `context`.
pub(crate) fn open(context: &Context, html: &str) -> Output {
    commands::open(context, &data_url(html), &options(), Duration::ZERO).unwrap()
}

pub(crate) fn data_url(html: &str) -> String {
    let html = html.replace('%', "%25").replace('#', "%23");
    format!("data:text/html,{html}")
}

pub(crate) fn options() -> Options {
    let chrome = std::env::var_os("STOPHIUM_CHROME")
        .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
    Options {
        identity: Identity {
            chrome: Some(chrome.into()),
            ..Identity::default()
        },
        ..Options::default()
    }
}

/// What [`serve`] answers: the HTML for a request path, given the server's port. An empty page
/// is answered `404 Not Found`. A page that starts with `HTTP/` is sent as it is, head and all.
pub(crate) type Pages = fn(&str, u16) -> String;

/// Serves `pages` on a free port of 127.0.0.1 for the rest of the test run. Pages reach it
/// as `localhost` too, another site, whose iframes Chromium runs in a process of their own.
pub(crate) fn serve(pages: Pages) -> u16 {
    listen(move |stream| answer(&stream, pages)).port()
}

/// Answers each connection to a free port of 127.0.0.1 on a thread of its own, for the rest
/// of the test run, as Chromium opens some connections it never sends a request on.
pub(crate) fn listen(answer: impl Fn(TcpStream) + Send + Sync + 'static) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let answer = Arc::clone(&answer);
            thread::spawn(move || answer(stream));
        }
    });
    address
}

/// Serves a small site on a free port of 127.0.0.1 for the rest of the test run: `/headers`
/// answers the request's headers as a JSON object, `/auth` answers `in` to the login `u:p`
/// and asks for a login otherwise, `/api/...` answers JSON, and every other path a page.
pub(crate) fn site() -> u16 {
    let address = listen(|stream| {
        let lines = BufReader::new(&stream).lines().map_while(io::Result::ok);
        let head: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
        let path = head.first().and_then(|line| line.split(' ').nth(1));
        let headers: Map<String, Value> = (head.iter().skip(1))
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().into()))
            .collect();
        let login = Value::from(format!("Basic {}", STANDARD.encode("u:p")));
        let (status, kind, body) = match path.unwrap_or("/") {
            "/headers" => (
                "200 OK",
                "application/json",
                Value::from(headers).to_string(),
            ),
            "/auth" if headers.get("authorization") == Some(&login) => {
                ("200 OK", "text/plain", "in".to_owned())
            }
            "/auth" => (
                "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"site\"",
                "text/plain",
                "out".to_owned(),
            ),
            api if api.starts_with("/api/") => {
                ("200 OK", "application/json", r#"{"real":true}"#.to_owned())
            }
            _ => ("200 OK", "text/html", "<title>site</title>".to_owned()),
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
        (&stream).write_all(reply.as_bytes()).ok();
    });
    address.port()
}

fn answer(mut stream: &TcpStream, pages: Pages) {
    let port = stream.local_addr().unwrap().port();
    let mut request = String::new();
    BufReader::new(stream).read_line(&mut request).ok();
    let page = pages(request.split(' ').nth(1).unwrap_or("/"), port);
    let status = if page.is_empty() {
        "404 Not Found"
    } else {
        "200 OK"
    };
    let (head, length) = (format!("HTTP/1.1 {status}"), page.len());
    let head = format!("{head}\r\nContent-Type: text/html\r\nConnection: close");
    let reply = if page.starts_with("HTTP/") {
        page
    } else {
        format!("{head}\r\nContent-Length: {length}\r\n\r\n{page}")
    };
    stream.write_all(reply.as_bytes()).ok();
}
