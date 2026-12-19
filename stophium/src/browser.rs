//! Native browser and page handles, and what they are built on: installing and starting
//! Chromium, the identity it presents, its tabs and pages, and the limits on what they spend.

pub(crate) mod context;
mod devices;
pub(crate) mod identity;
pub(crate) mod install;
pub(crate) mod launch;
pub(crate) mod limit;
mod loaded;
pub(crate) mod page;
mod pool;
mod start;
pub(crate) mod tab;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde_json::Value;

use crate::browser::identity::Identity;
use crate::cdp::Connection;
use crate::cdp::eval;
use crate::cdp::frame::Frame;
use crate::failure::{Code, Failure, Result};
pub use context::{BrowserContext, Context};
pub use loaded::Loaded;
pub use pool::{Outcome, Pool, Read, Settings, Status};
pub use start::Launch;

/// Installs the pinned browser into the shared cache and returns its executable.
///
/// # Errors
/// Returns an error if download, verification or extraction fails.
pub fn install() -> Result<PathBuf> {
    let source = std::env::var("STOPHIUM_DOWNLOAD_URL");
    install::ensure(source.as_deref().unwrap_or(install::RELEASES))
        .map_err(|message| Failure::new(Code::Io, message))
}

/// Starts a headless browser using `STOPHIUM_CHROME` or the installed executable.
///
/// # Errors
/// Returns an error if the browser is missing or fails to start.
pub fn launch() -> Result<Browser> {
    let given = std::env::var_os("STOPHIUM_CHROME").map(PathBuf::from);
    let path =
        install::chrome(given.as_deref()).map_err(|message| Failure::new(Code::Launch, message))?;
    Browser::launch_with_path(path)
}

/// A local Chromium process. Dropping this handle terminates it and removes its profile.
///
/// The browser runs in its own process group and does not die with this process: if this
/// process is killed with `SIGKILL`, nothing drops the handle and the browser keeps running.
/// Run an embedding service under a supervisor that ends the whole process tree, such as a
/// container or a cgroup.
pub struct Browser {
    connection: Connection,
    group: i32,
    process: Option<launch::Browser>,
    memory: Option<u64>,
}

impl Browser {
    /// Starts a headless browser as `launch` asks.
    ///
    /// # Errors
    /// Returns an error if Chromium is missing, cannot start, or its `block` lists cannot be
    /// fetched.
    pub fn launch(launch: &Launch) -> Result<Self> {
        let mut browser = Self::start(&launch.options()?)?;
        browser.memory = launch.memory;
        Ok(browser)
    }

    /// Starts a headless browser from an explicit Chromium executable.
    ///
    /// # Errors
    /// Returns an error if Chromium cannot be started or connected to.
    pub fn launch_with_path(path: impl AsRef<Path>) -> Result<Self> {
        let options = launch::Options {
            identity: Identity {
                chrome: Some(path.as_ref().to_owned()),
                ..Identity::default()
            },
            ..launch::Options::default()
        };
        Self::start(&options)
    }

    fn start(options: &launch::Options) -> Result<Self> {
        let process = launch::start(options, true, &AtomicBool::new(false))
            .map_err(|message| Failure::new(Code::Launch, message))?;
        let mut browser = Self::connect(&process, None)?;
        browser.process = Some(process);
        Ok(browser)
    }

    /// A handle on a browser this process started and still owns elsewhere. Dropping it only
    /// closes its connection.
    pub(crate) fn connect(process: &launch::Browser, memory: Option<u64>) -> Result<Self> {
        Ok(Self {
            connection: Connection::open(&process.ws_url)?,
            group: process.pid().as_raw_nonzero().get(),
            process: None,
            memory,
        })
    }

    /// Opens a blank tab. Several tabs can coexist in this browser.
    ///
    /// # Errors
    /// Returns an error if the browser cannot open or attach to a tab.
    pub fn new_page(&self) -> Result<Page<'_>> {
        let mut connection = self.connection.clone();
        let tab = tab::create(&mut connection, "about:blank", None, false)?;
        let attached = tab::attach(&mut connection, &tab).inspect_err(|_| {
            tab::close(&mut connection, &tab).ok();
        })?;
        Ok(Page {
            browser: self,
            tab,
            attached,
        })
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let Some(process) = &self.process else {
            return;
        };
        if self
            .connection
            .send("Browser.close", serde_json::json!({}), None)
            .is_ok()
        {
            launch::wait_for_exit(process.pid());
        }
    }
}

/// A tab borrowed from its browser. Dropping it closes only this tab.
pub struct Page<'browser> {
    browser: &'browser Browser,
    tab: tab::Tab,
    attached: tab::Attached,
}

impl Page<'_> {
    /// Navigates to a URL and waits for the document to load.
    ///
    /// # Errors
    /// Returns an error if navigation fails or times out.
    pub fn goto(&mut self, url: &str) -> Result<()> {
        let mut connection = self.browser.connection.clone();
        page::goto(&mut connection, &self.attached, url)?;
        Ok(())
    }

    /// Returns the current document title.
    ///
    /// # Errors
    /// Returns an error if the document cannot be read.
    pub fn title(&self) -> Result<String> {
        self.string("document.title")
    }

    /// Reads the visible body text.
    ///
    /// # Errors
    /// Returns an error if the document cannot be read.
    pub fn text(&self) -> Result<String> {
        self.string("document.body.innerText")
    }

    fn string(&self, expression: &str) -> Result<String> {
        let value = self.evaluate(expression)?;
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Failure::new(Code::Protocol, "expected document text"))
    }

    /// Evaluates a JavaScript expression in the page, awaiting a returned promise.
    ///
    /// # Errors
    /// Returns an error if the expression throws or the browser cannot return the result.
    pub fn evaluate(&self, expression: &str) -> Result<Value> {
        let mut frame = Frame::main(self.browser.connection.clone(), self.attached.clone());
        eval::evaluate(&mut frame, expression).map(|result| eval::value(&result))
    }

    /// Captures the viewport as PNG bytes.
    ///
    /// # Errors
    /// Returns an error if the browser cannot capture the viewport.
    pub fn screenshot(&self) -> Result<Vec<u8>> {
        let mut connection = self.browser.connection.clone();
        page::screenshot(&mut connection, &self.attached, false).map(|(png, _)| png)
    }
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        tab::close(&mut self.browser.connection.clone(), &self.tab).ok();
    }
}

#[cfg(test)]
mod tests {
    use crate::browser::{launch, tab};
    use crate::cli::testing;

    #[test]
    fn pages_share_one_process_and_close_independently() {
        let browser = launch().unwrap();
        let count = || {
            tab::list(&mut browser.connection.clone(), None)
                .unwrap()
                .len()
        };
        let initial = count();
        let mut guide = browser.new_page().unwrap();
        guide
            .goto(&testing::data_url("<title>Guide</title><p>Hello</p>"))
            .unwrap();
        {
            let other = browser.new_page().unwrap();
            assert_eq!(other.title().unwrap(), "");
            assert_eq!(count(), initial + 2);
            assert!(other.evaluate("throw Error('test')").is_err());
        }
        assert_eq!(count(), initial + 1);
        assert_eq!(guide.title().unwrap(), "Guide");
        assert_eq!(guide.text().unwrap(), "Hello");
        assert_eq!(guide.evaluate("Promise.resolve(2+2)").unwrap(), 4);
        assert!(
            guide
                .screenshot()
                .unwrap()
                .starts_with(b"\x89PNG\r\n\x1a\n")
        );
        drop(guide);
        assert_eq!(count(), initial);
    }
}
