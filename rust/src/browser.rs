//! A stophium browser: launched here or reached over DevTools.

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cdp::{Connection, Event};
use crate::chromium::{Chromium, Options};
use crate::error::{Error, Result};
use crate::page::Page;

/// A stophium browser driven over DevTools.
///
/// Calls block the calling thread. Open one `Browser` per thread to drive several at once.
pub struct Browser {
    connection: RefCell<Connection>,
    chromium: Option<Chromium>,
}

impl Browser {
    /// Starts stophium and connects to it. Dropping the browser stops it.
    ///
    /// # Errors
    ///
    /// [`Error::Launch`] when Chromium does not start, [`Error::Connection`] when DevTools
    /// does not answer.
    pub fn launch(options: &Options) -> Result<Self> {
        let chromium = Chromium::spawn(options, &AtomicBool::new(false))?;
        Ok(Self {
            connection: RefCell::new(Connection::open(chromium.ws_url())?),
            chromium: Some(chromium),
        })
    }

    /// Connects to a running browser, such as the address `stophium serve` prints.
    /// Dropping it leaves that browser running.
    ///
    /// # Errors
    ///
    /// [`Error::Connection`] when nothing answers at `ws_url`.
    pub fn connect(ws_url: &str) -> Result<Self> {
        Ok(Self {
            connection: RefCell::new(Connection::open(ws_url)?),
            chromium: None,
        })
    }

    /// The DevTools address of a browser this process launched.
    #[must_use]
    pub fn ws_url(&self) -> Option<&str> {
        self.chromium.as_ref().map(Chromium::ws_url)
    }

    /// Opens a new tab.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when Chromium cannot open or attach to the tab.
    pub fn new_page(&self) -> Result<Page<'_>> {
        let created = self.call("Target.createTarget", json!({"url": "about:blank"}), None)?;
        let target = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Page("Target.createTarget returned no targetId".to_owned()))?;
        Page::attach(self, target.to_owned())
    }

    pub(crate) fn call(&self, method: &str, params: Value, session: Option<&str>) -> Result<Value> {
        self.connection.borrow_mut().call(method, params, session)
    }

    pub(crate) fn wait_for(
        &self,
        wanted: impl Fn(&Event) -> bool,
        timeout: Duration,
        what: &str,
    ) -> Result<Event> {
        self.connection.borrow_mut().wait_for(wanted, timeout, what)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Browser;
    use crate::{Error, Identity, Options};

    fn launch() -> Browser {
        let chrome = std::env::var_os("STOPHIUM_CHROME")
            .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
        let options = Options {
            identity: Identity {
                chrome: chrome.into(),
                ..Identity::default()
            },
            ..Options::default()
        };
        Browser::launch(&options).unwrap()
    }

    #[test]
    fn a_page_loads_and_reads_back() {
        let browser = launch();
        let page = browser.new_page().unwrap();
        page.goto("data:text/html,<!doctype html><title>shop</title><h1>Shoes</h1><script>document.body.append('ran')</script>")
            .unwrap();
        assert_eq!(page.title().unwrap(), "shop");
        assert!(page.url().unwrap().starts_with("data:text/html,"));
        let html = page.content().unwrap();
        assert!(html.starts_with("<!DOCTYPE html><html>"), "{html}");
        assert!(html.ends_with("</script>ran</body></html>"), "{html}");
        assert_eq!(
            page.evaluate("Promise.resolve([1 + 1, 'two'])").unwrap(),
            json!([2, "two"])
        );
        assert!(page.screenshot().unwrap().starts_with(b"\x89PNG"));
        page.close().unwrap();
    }

    #[test]
    fn script_is_hidden_from_the_page_and_survives_navigation() {
        let browser = launch();
        let page = browser.new_page().unwrap();
        page.goto("data:text/html,<script>window.secret = 1</script>")
            .unwrap();
        assert_eq!(page.evaluate("typeof window.secret").unwrap(), "undefined");
        page.goto("data:text/html,<p>second</p>").unwrap();
        assert_eq!(
            page.evaluate("document.querySelector('p').textContent")
                .unwrap(),
            "second"
        );
    }

    #[test]
    fn failures_say_what_happened() {
        let browser = launch();
        let page = browser.new_page().unwrap();
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let refused = page.goto(&format!("http://{closed}/")).unwrap_err();
        assert!(
            matches!(&refused, Error::Page(message) if message.contains("ERR_CONNECTION_REFUSED")),
            "{refused}"
        );
        let thrown = page.evaluate("null.x").unwrap_err();
        assert!(
            matches!(&thrown, Error::Page(message) if message.contains("TypeError")),
            "{thrown}"
        );
    }
}
