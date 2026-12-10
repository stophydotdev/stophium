//! A real session for browser tests, closed and removed when it is dropped.

use std::path::PathBuf;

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
            chrome: chrome.into(),
            ..Identity::default()
        },
        ..Options::default()
    }
}
