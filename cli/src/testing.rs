//! A real session for browser tests, closed and removed when it is dropped.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::commands::{self, Context};
use crate::frame::Scope;
use crate::identity::{Identity, random_seed};
use crate::launch::Options;
use crate::session::Store;

/// A session whose browser runs the page a test gives it.
pub(crate) struct Session {
    pub(crate) context: Context,
    dir: PathBuf,
}

impl Session {
    /// A session whose browser the first `open` starts.
    pub(crate) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("stophium-test-{:016x}", random_seed()));
        Self {
            context: Context {
                store: Store::at(dir.join("sessions")),
                session: "test".to_owned(),
                tab: None,
                held: None,
            },
            dir,
        }
    }

    /// Starts a browser on `html`, served as a `data:` URL.
    pub(crate) fn open(html: &str) -> Self {
        let session = Self::new();
        session.goto(html);
        session
    }

    pub(crate) fn goto(&self, html: &str) {
        commands::open(&self.context, &data_url(html), &options()).unwrap();
    }

    pub(crate) fn scope(&self) -> Scope {
        Scope::open(&self.context).unwrap()
    }

    /// The value of `expression`, run in an isolated world of the tab's main frame.
    pub(crate) fn eval(&self, expression: &str) -> Value {
        let mut frame = self.scope().frame;
        let world = frame
            .call(
                "Page.createIsolatedWorld",
                json!({"frameId": frame.id, "worldName": "test"}),
            )
            .unwrap()["executionContextId"]
            .clone();
        let reply = frame
            .call(
                "Runtime.evaluate",
                json!({"expression": expression, "contextId": world, "returnByValue": true, "awaitPromise": true}),
            )
            .unwrap();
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

pub(crate) fn data_url(html: &str) -> String {
    format!(
        "data:text/html,{}",
        html.replace('%', "%25").replace('#', "%23")
    )
}

pub(crate) fn options() -> Options {
    let chrome = std::env::var_os("STOPHIUM_CHROME")
        .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
    Options {
        identity: Identity {
            chrome: chrome.into(),
            ..Identity::default()
        },
        ..Options::default()
    }
}
