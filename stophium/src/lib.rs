#![doc = include_str!("../README.md")]

mod browser;
mod cdp;
mod cli;
mod failure;
#[cfg(test)]
mod fakes;
mod home;
mod net;
mod poll;
mod state;

pub use browser::{Browser, Page, install, launch};
pub use cli::run_cli;
pub use failure::Failure as Error;
