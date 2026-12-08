//! What browser tests share: a browser from `STOPHIUM_CHROME` and pages made from HTML.

use crate::{Browser, Identity, Options, Page};

pub(crate) fn launch() -> Browser {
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

pub(crate) fn open<'b>(browser: &'b Browser, html: &str) -> Page<'b> {
    let page = browser.new_page().unwrap();
    let escaped = html.replace('%', "%25").replace('#', "%23");
    page.goto(&format!("data:text/html,{escaped}")).unwrap();
    page
}
