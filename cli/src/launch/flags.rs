//! The command-line flags that start a browser.

use std::path::PathBuf;

use super::Options;
use crate::identity::Identity;

/// The flags that start a browser: `serve` and `open` take them.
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
}

impl Launch {
    /// The launch options these flags ask for.
    pub(crate) fn options(self) -> Options {
        Options {
            identity: self.identity,
            headed: self.headed,
            proxy: self.proxy,
            user_data_dir: self.user_data_dir,
            ..Options::default()
        }
    }
}
