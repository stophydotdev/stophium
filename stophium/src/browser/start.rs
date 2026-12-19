//! What a library caller asks a browser to start with.

use std::path::PathBuf;

use crate::browser::identity::{Identity, Os};
use crate::browser::launch::Options;
use crate::failure::Result;
use crate::net::block::{self, Blocked, Flags};

/// Keeps WebRTC off every route but a proxy, which carries no UDP, so a page gathers no
/// address at all: neither the machine's own, which would give it away, nor one that could
/// disagree with the exit of a context's proxy. One browser serves contexts on many proxies,
/// so no single address could match them all.
const WEBRTC_PROXY_ONLY: &str = "--webrtc-ip-handling-policy=disable_non_proxied_udp";

/// How to start a browser. `Launch::default()` starts the installed build, headless, looking
/// like the host's own OS.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    /// The stophium Chromium binary. `STOPHIUM_CHROME`, else the installed build, when `None`.
    pub chrome: Option<PathBuf>,
    /// A device record to look like, made with `chromium/devices/capture.html`. Overrides `os`.
    pub device: Option<PathBuf>,
    /// The OS to look like, from a device record captured on it.
    pub os: Option<Os>,
    /// The seed for canvas, audio and WebGL readback noise, and for picking a device on `os`.
    /// Random when `None`.
    pub seed: Option<u64>,
    /// The language the browser reports, such as `de-DE`: `navigator.language`, Intl formats
    /// and `Accept-Language`.
    pub locale: Option<String>,
    /// What every page of the browser blocks.
    pub block: Vec<Blocked>,
    /// How much memory one renderer may hold while a read runs. A renderer past it is killed
    /// and the read fails.
    pub memory: Option<u64>,
    /// More Chromium switches, such as `--renderer-process-limit=4`, after stophium's own.
    pub args: Vec<String>,
}

impl Launch {
    /// The launch options for this browser, with its `--block` engine compiled.
    pub(crate) fn options(&self) -> Result<Options> {
        let identity = Identity {
            chrome: self
                .chrome
                .clone()
                .or_else(|| std::env::var_os("STOPHIUM_CHROME").map(PathBuf::from)),
            device: self.device.clone(),
            os: self.os,
            seed: self.seed,
            locale: self.locale.clone(),
            extra: [WEBRTC_PROXY_ONLY.to_owned()]
                .into_iter()
                .chain(self.args.iter().cloned())
                .collect(),
            ..Identity::default()
        };
        let flags = Flags {
            block: self.block.clone(),
            ..Flags::default()
        };
        Ok(Options {
            identity,
            block: block::engine(&flags)?,
            ..Options::default()
        })
    }
}
