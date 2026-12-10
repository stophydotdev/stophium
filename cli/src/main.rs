//! The `stophium` command line.

mod act;
mod allow;
mod auth;
mod batch;
mod block;
mod capture;
mod carried;
mod cdp;
mod challenge;
mod commands;
mod contexts;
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
mod held;
mod home;
mod identity;
mod input;
mod install;
#[cfg(target_os = "linux")]
mod keep;
mod launch;
mod limit;
mod lists;
#[cfg(test)]
mod login_site;
mod mcp;
mod network;
mod overrides;
mod page;
mod parse;
mod poll;
mod proxy;
mod read;
mod recording;
mod reference;
mod sealed;
mod session;
mod set;
mod skills;
mod snapshot;
mod state;
mod storage;
mod tab;
mod target;
#[cfg(test)]
mod testing;
mod wait;
mod watch;

use std::collections::BTreeMap;
use std::ffi::OsString;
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
    /// The browser context to work in, made by `context new`. Defaults to the session's own.
    #[arg(long, global = true, env = "STOPHIUM_CONTEXT")]
    context: Option<String>,
    /// The tab to use, by any unique start of its id. Defaults to the tab used last.
    #[arg(long, global = true)]
    tab: Option<String>,
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    /// While a command acts on the page, record each request whose address matches this
    /// pattern, with its body; `*` stands for any run of characters. Read them with
    /// `network requests` and `network responses`.
    #[arg(long, global = true, value_name = "GLOB")]
    capture: Vec<String>,
}

#[derive(Subcommand)]
enum Commands {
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
        /// Read the commands from this file instead of stdin.
        #[arg(long)]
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
    /// Holds a session's connection for its later commands. `open --keep` starts it.
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    Keep,
    #[command(flatten)]
    Recorder(recording::Recorder),
    #[command(flatten)]
    Session(SessionCommand),
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    #[cfg(target_os = "linux")]
    let _yielded = match keep::client(&args) {
        std::ops::ControlFlow::Break(code) => return code,
        std::ops::ControlFlow::Continue(yielded) => yielded,
    };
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
    } = parse::cli(args);
    let context = || -> Result<Context, Failure> {
        Ok(Context {
            within,
            tab,
            capture,
            ..Context::new(Store::from_env()?, &session)
        })
    };
    let result = match command {
        Commands::Serve(launch) => serve_browser(launch),
        Commands::Args { identity, block } => print_args(&identity, &block),
        Commands::Lists { action } => return print(&lists::run(action), json),
        Commands::Block(command) => return print(&block::run(command), json),
        Commands::Install(install) => install.run(),
        Commands::Relay => proxy::relay().map_err(|error| error.to_string()),
        #[cfg(target_os = "linux")]
        Commands::Keep => Store::from_env()
            .map_err(|failure| failure.to_string())
            .and_then(|store| keep::serve(&store, &session)),
        Commands::Recorder(job) => {
            stop_on_signals().and_then(|stop| recording::recorder(&job, &stop))
        }
        Commands::Mcp { launch, allow } => mcp::main(launch, allow, session),
        Commands::Batch { file } => return batch::main(file.as_deref(), context(), json),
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
    let (mut stdout, mut stderr) = (io::stdout().lock(), io::stderr().lock());
    ExitCode::from(write(outcome, json, &mut stdout, &mut stderr))
}

/// Writes what [`print`] prints to `stdout` and `stderr`, and returns the exit code: 0 once the
/// command succeeded and its output was written, else 1.
fn write(
    outcome: &Result<Output, Failure>,
    json: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> u8 {
    let printed = match outcome {
        Ok(output) if json => writeln!(stdout, "{}", output.json),
        Ok(output) => writeln!(stdout, "{}", output.text),
        Err(failure) if json => writeln!(stdout, "{}", failure.json()),
        Err(failure) => writeln!(stderr, "{failure}"),
    };
    u8::from(printed.is_err() || outcome.is_err())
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
