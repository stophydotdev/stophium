//! The `stophium` command line.

mod act;
mod allow;
mod auth;
mod batch;
mod capture;
mod carried;
mod cdp;
mod commands;
mod cookies;
mod dialog;
mod dispatch;
mod element;
mod eval;
mod failure;
#[cfg(test)]
mod fakes;
mod flow;
mod frame;
mod home;
mod identity;
mod input;
mod install;
mod launch;
#[cfg(test)]
mod login_site;
mod page;
mod poll;
mod proxy;
mod read;
mod reference;
mod sealed;
mod session;
mod snapshot;
mod state;
mod storage;
mod tab;
mod target;
#[cfg(test)]
mod testing;
mod wait;

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde::Serialize;

use crate::commands::{Context, Output};
use crate::dispatch::{SessionCommand, TabAction, session_command};
use crate::failure::Failure;
use crate::identity::Identity;
use crate::launch::Launch;
use crate::session::Store;

/// The open-source stealth browser for scrapers and AI agents.
#[derive(Parser)]
#[command(name = "stophium", version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
    #[command(flatten)]
    globals: Globals,
}

#[derive(clap::Args)]
struct Globals {
    /// The session to use. Each session is its own browser.
    #[arg(
        long,
        global = true,
        env = "STOPHIUM_SESSION",
        default_value = "default"
    )]
    session: String,
    /// The tab to use, by any unique start of its id. Defaults to the tab used last.
    #[arg(long, global = true)]
    tab: Option<String>,
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the browser and print its DevTools address for Playwright, Puppeteer or any CDP client.
    Serve(Launch),
    /// Print the binary, switches and environment for Playwright's own `launch()`, as JSON.
    Args {
        #[command(flatten)]
        identity: Identity,
    },
    /// Run a JSON array of commands, each an argv array, in order; stop at the first failure.
    Batch {
        /// Read the commands from this file instead of stdin.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Download the stophium browser this CLI needs, unless it is installed, and print its path.
    Install(install::Install),
    /// Relays a launch's connections through a proxy that needs a login. `open` and `serve`
    /// start it.
    #[command(hide = true)]
    Relay,
    #[command(flatten)]
    Session(SessionCommand),
}

fn main() -> ExitCode {
    let Cli {
        command,
        globals: Globals { session, tab, json },
    } = Cli::parse();
    let context = || -> Result<Context, Failure> {
        Ok(Context {
            tab,
            ..Context::new(Store::from_env()?, &session)
        })
    };
    let result = match command {
        Commands::Serve(launch) => serve_browser(launch),
        Commands::Args { identity } => print_args(&identity),
        Commands::Install(install) => install.run(),
        Commands::Relay => proxy::relay().map_err(|error| error.to_string()),
        Commands::Batch { file } => return batch::main(file.as_deref(), context(), json),
        Commands::Session(command) => {
            let ran = context().and_then(|context| allow::run(command, &context));
            return print(&ran, json);
        }
    };
    if let Err(message) = result {
        writeln!(io::stderr().lock(), "stophium: {message}").ok();
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Prints a command's result, or its failure: to stdout as JSON with `--json`, else to stderr
/// as text.
fn print(outcome: &Result<Output, Failure>, json: bool) -> ExitCode {
    let mut stdout = io::stdout().lock();
    let printed = match outcome {
        Ok(output) if json => writeln!(stdout, "{}", output.json),
        Ok(output) => writeln!(stdout, "{}", output.text),
        Err(failure) if json => writeln!(stdout, "{}", failure.json()),
        Err(failure) => writeln!(io::stderr().lock(), "{failure}"),
    };
    if printed.is_ok() && outcome.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// A flag that is set once the process is told to stop.
fn stop_on_signals() -> Result<Arc<AtomicBool>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in STOP_SIGNALS {
        signal_hook::flag::register(signal, Arc::clone(&stop))
            .map_err(|error| format!("signal handler: {error}"))?;
    }
    Ok(stop)
}

/// The signals that stop a command that waits: SIGTERM, SIGINT, SIGQUIT and SIGHUP.
const STOP_SIGNALS: [i32; 4] = [
    signal_hook::consts::SIGTERM,
    signal_hook::consts::SIGINT,
    signal_hook::consts::SIGQUIT,
    signal_hook::consts::SIGHUP,
];

/// A socket that has something to read once the process is told to stop, to wake a wait.
fn woken_by_signals() -> Result<UnixStream, String> {
    let failed = |error: io::Error| format!("signal handler: {error}");
    let (wake, woken) = UnixStream::pair().map_err(failed)?;
    for signal in STOP_SIGNALS {
        let woken = woken.try_clone().map_err(failed)?;
        signal_hook::low_level::pipe::register(signal, woken).map_err(failed)?;
    }
    Ok(wake)
}

/// Starts the browser and prints its DevTools address, then waits for it to exit or for a
/// signal to stop it.
fn serve_browser(launch: Launch) -> Result<(), String> {
    let options = launch.options().map_err(|failure| failure.to_string())?;
    let stop = stop_on_signals()?;
    let mut browser = launch::launch(&options, &stop)?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{}", browser.ws_url)
        .and_then(|()| stdout.flush())
        .map_err(|error| format!("stdout: {error}"))?;
    let wake = woken_by_signals()?;
    poll::exit(
        browser.pid(),
        Some(&wake),
        Duration::from_millis(100),
        || !browser.running() || stop.load(Ordering::SeqCst),
    );
    Ok(())
}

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
fn print_args(identity: &Identity) -> Result<(), String> {
    let device = identity.device()?;
    let launch = LaunchArgs {
        executable_path: identity.chrome()?,
        args: identity.switches(device.as_deref()),
        env: identity.env().into_iter().collect(),
        ignore_default_args: PLAYWRIGHT_TELLS,
    };
    let json = serde_json::to_string(&launch).map_err(|error| format!("json: {error}"))?;
    writeln!(io::stdout().lock(), "{json}").map_err(|error| format!("stdout: {error}"))
}
