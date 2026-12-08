//! The `stophium` command line.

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
use stophium::{Chromium, Identity, Options};

/// The open-source stealth browser for scrapers and AI agents.
#[derive(Parser)]
#[command(name = "stophium", version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the browser and print its DevTools address for Playwright, Puppeteer or any CDP client.
    Serve(Serve),
    /// Print the binary, switches and environment for Playwright's own `launch()`, as JSON.
    Args(IdentityArgs),
}

/// The binary and the identity it presents, shared by `serve` and `args`.
#[derive(clap::Args)]
struct IdentityArgs {
    /// The stophium Chromium binary itself, not a launcher script that forks it.
    #[arg(long, env = "STOPHIUM_CHROME")]
    chrome: PathBuf,
    /// A persona record captured with personas/capture.html.
    #[arg(long)]
    persona: Option<PathBuf>,
    /// Seed for canvas, audio and WebGL readback noise. Random when left out.
    #[arg(long)]
    seed: Option<u64>,
    /// IANA time zone the browser reports, such as `America/New_York`. Match it to the proxy's exit.
    #[arg(long)]
    timezone: Option<String>,
    /// Public IP that WebRTC reports. Match it to the proxy's exit.
    #[arg(long)]
    webrtc_ip: Option<String>,
    /// Extra Chromium switches, after `--`.
    #[arg(last = true)]
    extra: Vec<String>,
}

impl From<IdentityArgs> for Identity {
    fn from(args: IdentityArgs) -> Self {
        Self {
            chrome: args.chrome,
            persona: args.persona,
            seed: args.seed,
            timezone: args.timezone,
            webrtc_ip: args.webrtc_ip,
            extra: args.extra,
        }
    }
}

#[derive(clap::Args)]
struct Serve {
    #[command(flatten)]
    identity: IdentityArgs,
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

/// What Playwright's `chromium.launch()` takes: `executablePath`, `args` and `env`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LaunchArgs {
    executable_path: PathBuf,
    args: Vec<String>,
    env: BTreeMap<&'static str, String>,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Commands::Serve(serve) => serve_browser(&Options {
            identity: serve.identity.into(),
            headed: serve.headed,
            proxy: serve.proxy,
            user_data_dir: serve.user_data_dir,
        }),
        Commands::Args(identity) => print_args(&identity.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            writeln!(io::stderr().lock(), "stophium: {message}").ok();
            ExitCode::FAILURE
        }
    }
}

fn print_args(identity: &Identity) -> Result<(), String> {
    let launch = LaunchArgs {
        executable_path: identity.chrome.clone(),
        args: identity.switches(),
        env: identity.env().into_iter().collect(),
    };
    let json = serde_json::to_string(&launch).map_err(|error| format!("json: {error}"))?;
    writeln!(io::stdout().lock(), "{json}").map_err(|error| format!("stdout: {error}"))
}

fn serve_browser(options: &Options) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in signal_hook::consts::TERM_SIGNALS
        .iter()
        .chain([&signal_hook::consts::SIGHUP])
    {
        signal_hook::flag::register(*signal, Arc::clone(&stop))
            .map_err(|error| format!("signal handler: {error}"))?;
    }
    let mut browser = Chromium::spawn(options, &stop).map_err(|error| error.to_string())?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{}", browser.ws_url())
        .and_then(|()| stdout.flush())
        .map_err(|error| format!("stdout: {error}"))?;
    while browser.running() && !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
