//! The `stophium` command line: named sessions that agents drive one command at a time, batch
//! runs, MCP tools and recordings, on top of the library.

pub(crate) mod act;
pub(crate) mod allow;
pub(crate) mod auth;
pub(crate) mod batch;
pub(crate) mod budget;
pub(crate) mod capture;
pub(crate) mod carried;
pub(crate) mod challenge;
pub(crate) mod commands;
pub(crate) mod contexts;
pub(crate) mod cookies;
pub(crate) mod dialog;
pub(crate) mod dispatch;
pub(crate) mod downloads;
pub(crate) mod eval;
pub(crate) mod flags;
pub(crate) mod flow;
pub(crate) mod held;
#[cfg(test)]
pub(crate) mod login_site;
pub(crate) mod mcp;
pub(crate) mod network;
pub(crate) mod observe;
pub(crate) mod overrides;
pub(crate) mod parse;
pub(crate) mod read;
pub(crate) mod recording;
pub(crate) mod scope;
pub(crate) mod session;
pub(crate) mod set;
pub(crate) mod skills;
pub(crate) mod snapshot;
pub(crate) mod state;
pub(crate) mod storage;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod wait;
pub(crate) mod watch;

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{Parser, Subcommand};

use crate::browser::{install, launch};
use crate::net::{block, lists, proxy};
use crate::poll;

use serde::Serialize;

use crate::browser::identity::Identity;
use crate::cli::commands::{Context, Output};
use crate::cli::dispatch::SessionCommand;
use crate::cli::flags::Launch;
use crate::cli::session::Store;
use crate::failure::Failure;

/// The open-source stealth browser for scrapers and AI agents.
#[derive(Parser)]
#[command(name = "stophium", version)]
pub(crate) struct Cli {
    #[command(subcommand)]
    command: Commands,
    #[command(flatten)]
    globals: Globals,
}

#[derive(clap::Args)]
pub(crate) struct Globals {
    /// The session: each is its own browser. `default` when left out, but `mcp` starts one of
    /// its own.
    #[arg(long, global = true, env = "STOPHIUM_SESSION")]
    session: Option<String>,
    /// A context `context new` made; default the session's own.
    #[arg(long, global = true, env = "STOPHIUM_CONTEXT")]
    context: Option<String>,
    /// A tab, by any unique start of its id; default the last used.
    #[arg(long, global = true)]
    tab: Option<String>,
    /// Print JSON.
    #[arg(long, global = true)]
    json: bool,
    /// Record requests whose address matches, `*` for any run, with bodies, while the command
    /// acts; `network requests` reads them.
    #[arg(long, global = true, value_name = "GLOB")]
    capture: Vec<String>,
}

#[derive(Subcommand)]
pub(crate) enum Commands {
    /// Start the browser and print its DevTools address for Playwright, Puppeteer or any CDP client.
    Serve(Launch),
    /// Print the binary, switches and environment for Playwright's own `launch()`, as JSON.
    Args {
        #[command(flatten)]
        identity: Identity,
        #[command(flatten)]
        block: block::Flags,
    },
    /// List the filter lists `--block` uses and their age, or update them.
    Lists {
        #[command(subcommand)]
        action: Option<lists::Action>,
    },
    #[command(subcommand, hide = true)]
    Block(block::Command),
    /// Serve the session's commands as MCP tools over stdin and stdout.
    Mcp {
        #[command(flatten)]
        launch: Launch,
        #[command(flatten)]
        allow: allow::Allow,
    },
    /// Run a JSON array of commands, each an argv array, in order; stop at the first failure.
    Batch {
        /// The commands as a JSON array of argv arrays, such as
        /// `[["fill","@3abc","ada"],["click","@5abc"]]`, instead of stdin.
        commands: Option<String>,
        /// Read the commands from this file instead of stdin.
        #[arg(long, conflicts_with = "commands")]
        file: Option<PathBuf>,
    },
    /// Print instructions for agents, written for this version.
    Skills {
        #[command(subcommand)]
        action: skills::Skills,
    },
    /// Download the stophium browser this CLI needs, unless it is installed, and print its path.
    Install(install::Install),
    /// Relays a launch's connections through a proxy that needs a login. `open` and `serve`
    /// start it.
    #[command(hide = true)]
    Relay,
    #[command(flatten)]
    Recorder(recording::Recorder),
    #[command(flatten)]
    Session(SessionCommand),
}

/// Runs the `stophium` command line on this process's arguments.
#[doc(hidden)]
pub fn run_cli() -> ExitCode {
    let Cli {
        command,
        globals:
            Globals {
                session,
                context: within,
                tab,
                json,
                capture,
            },
    } = parse::cli();
    let context = || -> Result<Context, Failure> {
        Ok(Context {
            within,
            tab,
            capture,
            ..Context::new(Store::from_env()?, session.as_deref().unwrap_or("default"))
        })
    };
    let result = match command {
        Commands::Serve(launch) => serve_browser(launch),
        Commands::Args { identity, block } => print_args(&identity, &block),
        Commands::Lists { action } => return print(&lists::run(action), json),
        Commands::Block(command) => return print(&block::run(command), json),
        Commands::Install(install) => install.run(),
        Commands::Relay => proxy::relay().map_err(|error| error.to_string()),
        Commands::Recorder(job) => {
            stop_on_signals().and_then(|stop| recording::recorder(&job, &stop))
        }
        Commands::Mcp { launch, allow } => mcp::main(launch, allow, session),
        Commands::Batch { commands, file } => {
            let given = match commands {
                Some(text) => batch::Given::Text(text),
                None => batch::Given::File(file),
            };
            return batch::main(given, context(), json);
        }
        Commands::Skills { action } => return print(&skills::run(&action), json),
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
    if options.shared_cache.is_some() && browser.shared_cache.is_none() {
        writeln!(io::stderr().lock(), "stophium: {}", launch::CACHE_BUSY).ok();
    }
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
fn print_args(identity: &Identity, block: &block::Flags) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::{Cli, Commands};

    #[test]
    fn a_rule_that_starts_with_a_hyphen_is_a_value_not_a_flag() {
        let args = [
            "stophium",
            "args",
            "--chrome",
            "c",
            "--rules",
            "-ad-x",
            "--rules=-b-",
        ];
        let Commands::Args { block, .. } = Cli::try_parse_from(args).unwrap().command else {
            panic!("not the args command");
        };
        assert_eq!(block.rules, ["-ad-x", "-b-"]);
    }
}
