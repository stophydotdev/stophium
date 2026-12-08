//! Drive the stophium stealth browser from Rust.
//!
//! ```no_run
//! use stophium::{Browser, Identity, Options};
//!
//! let options = Options {
//!     identity: Identity { chrome: "/opt/stophium/chrome".into(), ..Identity::default() },
//!     ..Options::default()
//! };
//! let browser = Browser::launch(&options)?;
//! let page = browser.new_page()?;
//! page.goto("https://example.com")?;
//! let html = page.content()?;
//! # Ok::<(), stophium::Error>(())
//! ```

mod browser;
mod cdp;
mod chromium;
mod error;
mod identity;
mod page;
mod snapshot;

pub use browser::Browser;
pub use chromium::{Chromium, Options};
pub use error::{Error, Result};
pub use identity::Identity;
pub use page::Page;
pub use snapshot::{
    ElementState, ParseRefError, Rect, Ref, Snapshot, SnapshotNode, SnapshotOptions,
};
