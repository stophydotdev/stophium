//! The command-line flags that start a browser.

use std::path::PathBuf;

use super::Options;
use crate::failure::Failure;
use crate::identity::Identity;
use crate::input::Pace;
use crate::limit::Limits;

/// The flags that start a browser: `serve`, `mcp` and `open` take them.
#[derive(clap::Args, Clone, Default)]
pub(crate) struct Launch {
    #[command(flatten)]
    pub(crate) identity: Identity,
    /// Show a window instead of running headless.
    #[arg(long)]
    pub(crate) headed: bool,
    /// Proxy server, such as http://host:port. Send credentials from your CDP client.
    #[arg(long)]
    pub(crate) proxy: Option<String>,
    /// Keep the profile in this folder. A fresh profile is made and removed otherwise.
    #[arg(long)]
    pub(crate) user_data_dir: Option<PathBuf>,
    /// `shared` keeps the HTTP cache in one folder for every session, so files a page shares
    /// with earlier jobs come from disk. One browser holds it at a time; the others keep their
    /// own. A site can link sessions that share a cache through what it cached.
    #[arg(long, value_enum, default_value_t)]
    pub(crate) cache: Cache,
}

/// Where a browser keeps its HTTP cache.
#[derive(Clone, Copy, Default, clap::ValueEnum)]
pub(crate) enum Cache {
    /// In its own profile.
    #[default]
    Own,
    /// In the folder every session shares.
    Shared,
}

impl Launch {
    /// The launch options these flags ask for.
    pub(crate) fn options(self) -> Result<Options, Failure> {
        let shared_cache = match self.cache {
            Cache::Own => None,
            Cache::Shared => Some(crate::session::home()?.join("http-cache")),
        };
        Ok(Options {
            identity: self.identity,
            headed: self.headed,
            proxy: self.proxy,
            user_data_dir: self.user_data_dir,
            allowed: Vec::new(),
            pace: Pace::Human,
            limits: Limits::default(),
            shared_cache,
        })
    }
}
