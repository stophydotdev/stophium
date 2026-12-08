//! The `stophium` command line.

mod launch;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use clap::{Parser, Subcommand};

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
}

#[derive(clap::Args)]
struct Serve {
    /// The stophium Chromium binary.
    #[arg(long, env = "STOPHIUM_CHROME")]
    chrome: PathBuf,
    /// Show a window instead of running headless.
    #[arg(long)]
    headed: bool,
    /// DevTools port. 0 picks a free one.
    #[arg(long, default_value_t = 0)]
    port: u16,
    /// A persona record captured with personas/capture.html.
    #[arg(long)]
    persona: Option<PathBuf>,
    /// Seed for canvas, audio and WebGL readback noise. Random when left out.
    #[arg(long)]
    seed: Option<u64>,
    /// Proxy server, such as http://host:port. Send credentials from your CDP client.
    #[arg(long)]
    proxy: Option<String>,
    /// IANA time zone the browser reports, such as `America/New_York`. Match it to the proxy's exit.
    #[arg(long)]
    timezone: Option<String>,
    /// Public IP that WebRTC reports. Match it to the proxy's exit.
    #[arg(long)]
    webrtc_ip: Option<String>,
    /// Keep the profile in this folder. A fresh profile is made and removed otherwise.
    #[arg(long)]
    user_data_dir: Option<PathBuf>,
    /// Extra Chromium switches, after `--`.
    #[arg(last = true)]
    extra: Vec<String>,
}

impl Serve {
    fn options(self) -> launch::Options {
        launch::Options {
            chrome: self.chrome,
            headed: self.headed,
            port: self.port,
            persona: self.persona,
            seed: self.seed,
            proxy: self.proxy,
            timezone: self.timezone,
            webrtc_ip: self.webrtc_ip,
            user_data_dir: self.user_data_dir,
            extra: self.extra,
        }
    }
}

fn main() -> ExitCode {
    let Commands::Serve(serve) = Cli::parse().command;
    match serve_browser(&serve.options()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            writeln!(io::stderr().lock(), "stophium: {message}").ok();
            ExitCode::FAILURE
        }
    }
}

fn serve_browser(options: &launch::Options) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in signal_hook::consts::TERM_SIGNALS {
        signal_hook::flag::register(*signal, Arc::clone(&stop))
            .map_err(|error| format!("signal handler: {error}"))?;
    }
    let mut browser = launch::launch(options)?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{}", browser.ws_url)
        .and_then(|()| stdout.flush())
        .map_err(|error| format!("stdout: {error}"))?;
    while browser.running() && !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
