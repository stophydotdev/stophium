//! The `stophium` command line.

mod act;
mod allow;
mod args;
mod auth;
mod batch;
mod block;
mod block_check;
mod browser;
mod cache;
mod capture;
mod carried;
mod cdp;
mod challenge;
mod commands;
mod contexts;
mod cookie_input;
mod cookies;
mod dialog;
mod dispatch;
mod download;
mod element;
mod engines;
mod exit;
mod failure;
#[cfg(test)]
mod fakes;
mod flow;
mod form;
mod frame;
mod held;
mod http;
mod identity;
mod import;
mod input;
mod install;
mod keychain;
mod launch;
mod limit;
mod lists;
mod login;
#[cfg(test)]
mod login_site;
mod markdown;
mod marks;
mod mcp;
mod network;
mod page;
mod peer;
mod proxy;
mod read;
mod recording;
mod reference;
mod relay;
mod sealed;
mod session;
mod skills;
mod snapshot;
mod state;
mod state_file;
mod storage;
mod tab;
mod target;
#[cfg(test)]
mod testing;
mod totp;
mod tunnel;
mod vault;
mod wait;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use clap::{Parser, Subcommand};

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
    Block(block_check::Command),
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
    #[command(flatten)]
    Recorder(recording::Recorder),
    #[command(flatten)]
    Session(SessionCommand),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    let result = match cli.command {
        Commands::Serve(launch) => launch
            .options()
            .map_err(|failure| failure.to_string())
            .and_then(|options| serve_browser(&options)),
        Commands::Args { identity, block } => args::print(&identity, &block),
        Commands::Lists { action } => return print(&lists::run(action), json),
        Commands::Block(command) => return print(&block_check::run(command), json),
        Commands::Install(install) => install.run(),
        Commands::Relay => relay::run().map_err(|error| error.to_string()),
        Commands::Recorder(job) => {
            stop_on_signals().and_then(|stop| recording::recorder(&job, &stop))
        }
        Commands::Mcp { launch, allow } => return mcp::main(launch, allow, cli.session),
        Commands::Batch { file } => {
            return batch::main(
                file.as_deref(),
                context(cli.session, cli.context, cli.tab, cli.capture),
                json,
            );
        }
        Commands::Skills { action } => return print(&skills::run(&action), json),
        Commands::Session(command) => {
            let context = context(cli.session, cli.context, cli.tab, cli.capture);
            return print(
                &context.and_then(|context| allow::run(command, &context)),
                json,
            );
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            writeln!(io::stderr().lock(), "stophium: {message}").ok();
            ExitCode::FAILURE
        }
    }
}

/// The context of one command of the command line.
fn context(
    session: String,
    within: Option<String>,
    tab: Option<String>,
    capture: Vec<String>,
) -> Result<Context, Failure> {
    Ok(Context {
        store: Store::from_env()?,
        session,
        within,
        tab,
        held: None,
        capture,
        budget: std::rc::Rc::default(),
    })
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
    for signal in signal_hook::consts::TERM_SIGNALS
        .iter()
        .chain([&signal_hook::consts::SIGHUP])
    {
        signal_hook::flag::register(*signal, Arc::clone(&stop))
            .map_err(|error| format!("signal handler: {error}"))?;
    }
    Ok(stop)
}

fn serve_browser(options: &launch::Options) -> Result<(), String> {
    let stop = stop_on_signals()?;
    let mut browser = launch::launch(options, &stop)?;
    if options.shared_cache.is_some() && browser.shared_cache.is_none() {
        writeln!(io::stderr().lock(), "stophium: {}", launch::CACHE_BUSY).ok();
    }
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{}", browser.ws_url)
        .and_then(|()| stdout.flush())
        .map_err(|error| format!("stdout: {error}"))?;
    while browser.running() && !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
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
