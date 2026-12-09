//! The `stophium` command line.

mod block;
mod block_check;
mod cache;
mod cdp;
mod commands;
mod engines;
mod failure;
mod http;
mod identity;
mod launch;
mod lists;
mod page;
mod session;
mod tab;

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde::Serialize;

use crate::commands::{Context, Move, Output};
use crate::failure::Failure;
use crate::identity::Identity;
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
    #[command(flatten)]
    Session(SessionCommand),
}

/// Commands that drive a named session's browser.
#[derive(Subcommand)]
#[expect(
    clippy::large_enum_variant,
    reason = "parsed once per run, so its size costs nothing"
)]
enum SessionCommand {
    /// Open a page in the session's tab, starting the session's browser if needed.
    Open {
        url: String,
        #[command(flatten)]
        launch: Launch,
    },
    /// Go back one page.
    Back,
    /// Go forward one page.
    Forward,
    /// Load the page again.
    Reload,
    /// Print the tab's address or title.
    Get {
        #[command(subcommand)]
        what: Get,
    },
    /// List, open, select or close tabs. Lists them with no subcommand.
    Tab {
        #[command(subcommand)]
        action: Option<TabAction>,
    },
    /// Save a PNG of the tab.
    Screenshot {
        #[arg(default_value = "screenshot.png")]
        path: PathBuf,
        /// The whole page, not just the visible part.
        #[arg(long)]
        full: bool,
    },
    /// Stop the session's browser.
    Close,
    /// List running sessions.
    Sessions,
}

#[derive(Subcommand)]
enum Get {
    Url,
    Title,
}

#[derive(Subcommand)]
enum TabAction {
    /// List the tabs; `*` marks the one commands use.
    List,
    /// Open a tab, optionally at an address, and use it from now on.
    New { url: Option<String> },
    /// Use the tab named by `--tab` from now on.
    Select { tab: String },
    /// Close the tab named by `--tab`, or the current one.
    Close,
}

#[derive(clap::Args)]
struct Launch {
    #[command(flatten)]
    identity: Identity,
    #[command(flatten)]
    block: block::Flags,
    /// Show a window instead of running headless.
    #[arg(long)]
    headed: bool,
    /// Proxy server, such as http://host:port. Send credentials from your CDP client.
    #[arg(long)]
    proxy: Option<String>,
    /// Keep the profile in this folder. A fresh profile is made and removed otherwise.
    #[arg(long)]
    user_data_dir: Option<PathBuf>,
}

impl Launch {
    fn options(self) -> Result<launch::Options, Failure> {
        Ok(launch::Options {
            block: block::engine(&self.block)?,
            identity: self.identity,
            headed: self.headed,
            proxy: self.proxy,
            user_data_dir: self.user_data_dir,
        })
    }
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    let result = match cli.command {
        Commands::Serve(launch) => launch
            .options()
            .map_err(|failure| failure.to_string())
            .and_then(|options| serve_browser(&options)),
        Commands::Args { identity, block } => print_args(&identity, &block),
        Commands::Lists { action } => return report(&lists::run(action), json),
        Commands::Block(command) => return report(&block_check::run(command), json),
        Commands::Session(command) => return run_session(command, cli.session, cli.tab, json),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            writeln!(io::stderr().lock(), "stophium: {message}").ok();
            ExitCode::FAILURE
        }
    }
}

/// Runs a session command and prints what it returns.
fn run_session(
    command: SessionCommand,
    session: String,
    tab: Option<String>,
    json: bool,
) -> ExitCode {
    let outcome = Store::from_env().and_then(|store| {
        let context = Context {
            store,
            session,
            tab,
        };
        session_command(command, &context)
    });
    report(&outcome, json)
}

/// Prints a command's result, or its failure: to stdout as JSON with `--json`, else to
/// stderr as text.
fn report(outcome: &Result<Output, Failure>, json: bool) -> ExitCode {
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

fn session_command(command: SessionCommand, context: &Context) -> Result<Output, Failure> {
    match command {
        SessionCommand::Open { url, launch } => commands::open(context, &url, &launch.options()?),
        SessionCommand::Back => commands::travel(context, Move::Back),
        SessionCommand::Forward => commands::travel(context, Move::Forward),
        SessionCommand::Reload => commands::travel(context, Move::Reload),
        SessionCommand::Get { what } => commands::get(context, matches!(what, Get::Title)),
        SessionCommand::Tab { action } => match action {
            None | Some(TabAction::List) => commands::tabs(context),
            Some(TabAction::New { url }) => commands::new_tab(context, url.as_deref()),
            Some(TabAction::Select { tab }) => commands::select_tab(context, &tab),
            Some(TabAction::Close) => commands::close_tab(context),
        },
        SessionCommand::Screenshot { path, full } => commands::screenshot(context, &path, full),
        SessionCommand::Close => commands::close(context),
        SessionCommand::Sessions => commands::sessions(&context.store),
    }
}

fn print_args(identity: &Identity, block: &block::Flags) -> Result<(), String> {
    let engine = block::engine(block).map_err(|failure| failure.to_string())?;
    let mut args = identity.switches();
    args.extend(engine.as_deref().map(block::switch));
    let launch = LaunchArgs {
        executable_path: identity.chrome.clone(),
        args,
        env: identity.env().into_iter().collect(),
        ignore_default_args: PLAYWRIGHT_TELLS,
    };
    let json = serde_json::to_string(&launch).map_err(|error| format!("json: {error}"))?;
    writeln!(io::stdout().lock(), "{json}").map_err(|error| format!("stdout: {error}"))
}

fn serve_browser(options: &launch::Options) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in signal_hook::consts::TERM_SIGNALS
        .iter()
        .chain([&signal_hook::consts::SIGHUP])
    {
        signal_hook::flag::register(*signal, Arc::clone(&stop))
            .map_err(|error| format!("signal handler: {error}"))?;
    }
    let mut browser = launch::launch(options, &stop)?;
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
