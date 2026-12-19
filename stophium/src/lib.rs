#![doc = include_str!("../README.md")]
#![cfg_attr(
    not(feature = "cli"),
    expect(
        dead_code,
        unused_imports,
        reason = "the core is shared with the command line, and the library API reaches only part of it"
    )
)]

mod browser;
mod cdp;
#[cfg(feature = "cli")]
mod cli;
mod failure;
#[cfg(test)]
mod fakes;
mod home;
mod net;
mod poll;
mod state;

pub use browser::identity::Os;
pub use browser::{
    Admission, Admitted, Browser, BrowserContext, Context, Launch, Loaded, Outcome, Page, Parked,
    Pool, Read, Session, Settings, Sizing, Status, install, launch,
};
#[cfg(feature = "cli")]
pub use cli::run_cli;
pub use failure::Failure as Error;
pub use net::block::Blocked;
pub use net::challenge::Challenge;
pub use net::proxy::Bytes;
pub use state::cookies::Cookie;
pub use state::{Item, Origin, State};
