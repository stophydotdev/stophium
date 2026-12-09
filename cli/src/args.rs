//! `args`: the binary, switches and environment for Playwright's own `launch()`.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::PathBuf;

use serde::Serialize;

use crate::block;
use crate::identity::Identity;
use crate::launch;

/// Switches Playwright adds by default that change what a page can observe, so stophium
/// asks Playwright to leave them out. Each must match Playwright's switch exactly.
const PLAYWRIGHT_TELLS: &[&str] = &[
    "--enable-automation",
    "--disable-extensions",
    "--disable-component-extensions-with-background-pages",
    "--disable-component-update",
    "--disable-default-apps",
    "--disable-popup-blocking",
    "--disable-back-forward-cache",
    "--disable-ipc-flooding-protection",
    "--force-color-profile=srgb",
    "--hide-scrollbars",
];

/// What Playwright's `chromium.launch()` takes: `executablePath`, `args`, `env` and
/// `ignoreDefaultArgs`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LaunchArgs {
    executable_path: PathBuf,
    args: Vec<String>,
    env: BTreeMap<&'static str, String>,
    ignore_default_args: &'static [&'static str],
}

/// Prints what Playwright's `chromium.launch()` needs for this identity, as JSON.
pub(crate) fn print(identity: &Identity, block: &block::Flags) -> Result<(), String> {
    let device = identity.device()?;
    let chrome = identity.chrome()?;
    let engine = block::engine(block).map_err(|failure| failure.to_string())?;
    if engine.is_some() {
        launch::can_block(&chrome)?;
    }
    let mut args = identity.switches(device.as_deref());
    args.extend(engine.as_deref().map(block::switch));
    let launch = LaunchArgs {
        executable_path: chrome,
        args,
        env: identity.env().into_iter().collect(),
        ignore_default_args: PLAYWRIGHT_TELLS,
    };
    let json = serde_json::to_string(&launch).map_err(|error| format!("json: {error}"))?;
    writeln!(io::stdout().lock(), "{json}").map_err(|error| format!("stdout: {error}"))
}
