//! The command-line flags that start a browser.

use std::path::PathBuf;

use super::Options;
use crate::block;
use crate::failure::{Code, Failure};
use crate::identity::Identity;
use crate::proxy::{Lookup, Upstream};

/// The flags that start a browser: `serve`, `mcp` and `open` take them.
#[derive(clap::Args, Clone, Default)]
pub(crate) struct Launch {
    #[command(flatten)]
    pub(crate) identity: Identity,
    #[command(flatten)]
    pub(crate) block: block::Flags,
    /// Show a window instead of running headless.
    #[arg(long)]
    pub(crate) headed: bool,
    /// Proxy server: http://user:pass@host:port or socks5://user:pass@host:port, login
    /// optional. The time zone, locale and WebRTC address follow its exit unless set.
    #[arg(long)]
    pub(crate) proxy: Option<String>,
    /// Skip the exit lookup that matches the time zone, locale and WebRTC address to --proxy.
    #[arg(long)]
    pub(crate) no_geo: bool,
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
    /// The launch options these flags ask for, after one lookup of the proxy's exit unless
    /// `--no-geo`.
    pub(crate) fn options(self) -> Result<Options, Failure> {
        self.options_by(&Lookup::geojs())
    }

    /// [`Launch::options`], with the proxy's exit found by `lookup`.
    pub(crate) fn options_by(self, lookup: &Lookup) -> Result<Options, Failure> {
        let shared_cache = match self.cache {
            Cache::Own => None,
            Cache::Shared => Some(crate::home::cache()?.join("http-cache")),
        };
        let proxy = self.proxy.as_deref().map(Upstream::parse).transpose();
        let proxy = proxy.map_err(|error| Failure::new(Code::Usage, error))?;
        let mut identity = self.identity;
        if let Some(proxy) = proxy.as_ref().filter(|_| !self.no_geo) {
            lookup.match_identity(proxy, &mut identity)?;
        }
        Ok(Options {
            block: block::engine(&self.block)?,
            identity,
            headed: self.headed,
            proxy,
            user_data_dir: self.user_data_dir,
            shared_cache,
            ..Options::default()
        })
    }
}
