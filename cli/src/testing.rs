//! A real session for browser tests, closed and removed when it is dropped.

use std::path::PathBuf;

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
    /// Starts a browser on `html`, served as a `data:` URL.
    pub(crate) fn open(html: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("stophium-test-{:016x}", random_seed()));
        let session = Self {
            context: Context {
                store: Store::at(dir.join("sessions")),
                session: "test".to_owned(),
                tab: None,
            },
            dir,
        };
        commands::open(&session.context, &data_url(html), &options()).unwrap();
        session
    }

    pub(crate) fn scope(&self) -> Scope {
        Scope::open(&self.context).unwrap()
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
