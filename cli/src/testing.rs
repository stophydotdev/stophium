//! A real session for browser tests, closed and removed when it is dropped, and a local web
//! server for pages that need real addresses.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use clap::Parser;
use serde_json::{Value, json};

use crate::commands::{self, Context, Output};
use crate::failure::{Code, Failure, Result};
use crate::identity::{Identity, random_seed};
use crate::launch::Options;
use crate::session::Store;
use crate::{Cli, Commands, SessionCommand};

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

    pub(crate) fn goto(&self, html: &str) {
        open(&self.context, html);
    }

    /// The value of `expression`, run in an isolated world of the tab's main frame.
    pub(crate) fn eval(&self, expression: &str) -> Value {
        let (_, mut connection, _, tab) = commands::current_attached(&self.context).unwrap();
        let session = Some(tab.session.as_str());
        let world = json!({"frameId": tab.id, "worldName": "test"});
        let world = connection.call("Page.createIsolatedWorld", world, session);
        let run = json!({"expression": expression, "contextId": world.unwrap()["executionContextId"],
            "returnByValue": true, "awaitPromise": true});
        let reply = connection.call("Runtime.evaluate", run, session).unwrap();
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

/// Runs the command line `words` on `context` as `stophium` does.
pub(crate) fn run(context: &Context, words: &[&str]) -> Result<Output> {
    let (command, tab) = command(words)?;
    let context = Context {
        tab: tab.or_else(|| context.tab.clone()),
        ..Context::new(context.store.clone(), &context.session)
    };
    crate::dispatch::run(command, &context)
}

/// The session command `words` name, as the command line reads them, and its `--tab`.
pub(crate) fn command(words: &[&str]) -> Result<(SessionCommand, Option<String>)> {
    let line = ["stophium"].into_iter().chain(words.iter().copied());
    let usage = |message: String| Failure::new(Code::Usage, message);
    let cli = Cli::try_parse_from(line).map_err(|error| usage(error.to_string()))?;
    let Commands::Session(command) = cli.command else {
        return Err(usage(format!("{words:?} is not a session command")));
    };
    Ok((command, cli.globals.tab))
}

/// Opens `html`, served as a `data:` URL, as `open` does in `context`.
pub(crate) fn open(context: &Context, html: &str) -> Output {
    commands::open(context, &data_url(html), &options()).unwrap()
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
