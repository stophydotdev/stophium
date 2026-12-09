//! The `stophium` command line.

mod act;
mod allow;
mod args;
mod batch;
mod capture;
mod carried;
mod cdp;
mod commands;
mod dialog;
mod element;
mod failure;
mod flow;
mod frame;
mod held;
mod identity;
mod input;
mod launch;
mod limit;
mod markdown;
mod marks;
mod mcp;
mod network;
mod page;
mod read;
mod recording;
mod reference;
mod session;
mod skills;
mod snapshot;
mod tab;
mod target;
#[cfg(test)]
mod testing;
mod wait;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use clap::{Parser, Subcommand};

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
    Args(Identity),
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
    #[command(flatten)]
    Recorder(recording::Recorder),
    #[command(flatten)]
    Session(SessionCommand),
}

/// Commands that drive a named session's browser.
#[derive(Subcommand)]
enum SessionCommand {
    /// Open a page in the session's tab, starting the session's browser if needed.
    Open {
        url: String,
        #[command(flatten)]
        launch: Launch,
        #[command(flatten)]
        allow: allow::Allow,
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
        /// The whole page, not just the visible part. Chromium resizes the page to capture it,
        /// which fires `resize` events the page can see.
        #[arg(long)]
        full: bool,
        /// Draw a numbered box on each element with a ref, and print which number is which.
        #[arg(long)]
        marks: bool,
    },
    /// Stop the session's browser.
    Close,
    /// List running sessions.
    Sessions,
    #[command(flatten)]
    Read(read::ReadCommand),
    #[command(flatten)]
    Act(act::ActCommand),
    #[command(flatten)]
    Flow(flow::FlowCommand),
    #[command(flatten)]
    Capture(capture::CaptureCommand),
    #[command(flatten)]
    Report(network::ReportCommand),
    #[command(flatten)]
    Recording(recording::RecordingCommand),
}

#[derive(Subcommand)]
enum Get {
    Url,
    Title,
    #[command(flatten)]
    Element(read::GetElement),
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

#[derive(clap::Args, Clone)]
struct Launch {
    #[command(flatten)]
    identity: Identity,
    /// Show a window instead of running headless.
    #[arg(long)]
    headed: bool,
    /// Proxy server, such as http://host:port. Send credentials from your CDP client.
    #[arg(long)]
    proxy: Option<String>,
    /// Keep the profile in this folder. A fresh profile is made and removed otherwise.
    #[arg(long)]
    user_data_dir: Option<PathBuf>,
    /// `shared` keeps the HTTP cache in one folder for every session, so files a page shares
    /// with earlier jobs come from disk. One browser holds it at a time; the others keep their
    /// own. A site can link sessions that share a cache through what it cached.
    #[arg(long, value_enum, default_value_t)]
    cache: Cache,
}

/// Where a browser keeps its HTTP cache.
#[derive(Clone, Copy, Default, clap::ValueEnum)]
enum Cache {
    /// In its own profile.
    #[default]
    Own,
    /// In the folder every session shares.
    Shared,
}

impl Launch {
    fn options(self) -> Result<launch::Options, Failure> {
        let shared_cache = match self.cache {
            Cache::Own => None,
            Cache::Shared => Some(session::home()?.join("http-cache")),
        };
        Ok(launch::Options {
            identity: self.identity,
            headed: self.headed,
            proxy: self.proxy,
            user_data_dir: self.user_data_dir,
            allowed: Vec::new(),
            pace: input::Pace::Human,
            limits: limit::Limits::default(),
            shared_cache,
        })
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    let result = match cli.command {
        Commands::Serve(launch) => launch
            .options()
            .map_err(|failure| failure.message)
            .and_then(|options| serve_browser(&options)),
        Commands::Args(identity) => args::print(&identity),
        Commands::Recorder(job) => {
            stop_on_signals().and_then(|stop| recording::recorder(&job, &stop))
        }
        Commands::Mcp { launch, allow } => return mcp::main(launch, allow, cli.session),
        Commands::Batch { file } => {
            let context = Store::from_env().map(|store| Context {
                store,
                session: cli.session,
                tab: cli.tab,
                held: None,
                capture: cli.capture,
                budget: std::rc::Rc::default(),
            });
            return batch::main(file.as_deref(), context, json);
        }
        Commands::Skills { action } => return print(&skills::run(&action), json),
        Commands::Session(command) => {
            let context = Store::from_env().map(|store| Context {
                store,
                session: cli.session,
                tab: cli.tab,
                held: None,
                capture: cli.capture,
                budget: std::rc::Rc::default(),
            });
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

fn session_command(command: SessionCommand, context: &Context) -> Result<Output, Failure> {
    match command {
        SessionCommand::Open { url, launch, allow } => {
            let options = launch::Options {
                allowed: allow.allow,
                pace: allow.pace,
                limits: allow.limit.unwrap_or_default(),
                ..launch.options()?
            };
            commands::open(context, &url, &options)
        }
        SessionCommand::Back => commands::travel(context, Move::Back),
        SessionCommand::Forward => commands::travel(context, Move::Forward),
        SessionCommand::Reload => commands::travel(context, Move::Reload),
        SessionCommand::Get {
            what: Get::Element(what),
        } => read::get(context, &what),
        SessionCommand::Get { what } => commands::get(context, matches!(what, Get::Title)),
        SessionCommand::Tab { action } => match action {
            None | Some(TabAction::List) => commands::tabs(context),
            Some(TabAction::New { url }) => commands::new_tab(context, url.as_deref()),
            Some(TabAction::Select { tab }) => commands::select_tab(context, &tab),
            Some(TabAction::Close) => commands::close_tab(context),
        },
        SessionCommand::Screenshot { path, full, marks } if marks => {
            capture::marked(context, &path, full)
        }
        SessionCommand::Screenshot { path, full, .. } => commands::screenshot(context, &path, full),
        SessionCommand::Close => commands::close(context),
        SessionCommand::Sessions => commands::sessions(&context.store),
        SessionCommand::Read(command) => read::run(context, command),
        SessionCommand::Act(command) => act::run(context, command),
        SessionCommand::Flow(command) => flow::run(context, command),
        SessionCommand::Capture(command) => capture::run(context, command),
        SessionCommand::Report(command) => network::run(context, command),
        SessionCommand::Recording(command) => recording::run(context, command),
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
