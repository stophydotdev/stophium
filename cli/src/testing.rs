//! A real session for browser tests, closed and removed when it is dropped, and a local web
//! server for pages that need real addresses.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use crate::commands::{self, Context};
use crate::identity::{Identity, random_seed};
use crate::launch::Options;
use crate::session::Store;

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
}

impl Drop for Session {
    fn drop(&mut self) {
        commands::close(&self.context).ok();
        std::fs::remove_dir_all(&self.dir).ok();
    }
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
