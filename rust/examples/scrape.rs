//! Opens a page in stophium and prints its title and rendered HTML.
//!
//! `STOPHIUM_CHROME=<stophium> cargo run -p stophium --example scrape -- https://example.com`

use std::error::Error;
use std::io::{self, Write};
use std::process::ExitCode;

use stophium::{Browser, Identity, Options};

fn main() -> ExitCode {
    match scrape() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            writeln!(io::stderr().lock(), "scrape: {error}").ok();
            ExitCode::FAILURE
        }
    }
}

fn scrape() -> Result<(), Box<dyn Error>> {
    let url = std::env::args().nth(1).ok_or("usage: scrape <url>")?;
    let chrome = std::env::var_os("STOPHIUM_CHROME").ok_or("set STOPHIUM_CHROME")?;
    let options = Options {
        identity: Identity {
            chrome: chrome.into(),
            ..Identity::default()
        },
        ..Options::default()
    };
    let browser = Browser::launch(&options)?;
    let page = browser.new_page()?;
    page.goto(&url)?;
    let title = page.title()?;
    let html = page.content()?;
    writeln!(io::stdout().lock(), "{title}\n\n{html}")?;
    Ok(())
}
