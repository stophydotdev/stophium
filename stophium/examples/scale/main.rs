//! Measures stophium at scale: many one-off reads at once through a [`stophium::Pool`], or many
//! open sessions sitting idle, on a mixed local site behind a logged-in proxy. Memory is the
//! proportional set size (PSS) of every Chromium process, so memory two processes share counts
//! once.
//!
//! ```text
//! cargo run --release -p stophium --example scale -- reads --reads 200 --concurrency 50
//! cargo run --release -p stophium --example scale -- sessions --sessions 100 --idle 10
//! ```
//!
//! Each run writes one Markdown table row; `--header` writes the table's header first. Flags:
//! `--label`, `--browsers` (per device), `--contexts` (reads or sessions to a browser; 3
//! reads, or the sessions [`stophium::Sizing`] fits, when left out),
//! `--per-core` (reads at once per core), `--retire-above` (MB of PSS past which a browser
//! takes no new reads; half the machine's memory if left out), `--per-read` and `--reserve`
//! (MB), `--block fonts,ads` (a comma list of [`stophium::Blocked`] names on top of the
//! images, fonts and media the pool blocks when the browser can; `none` loads everything),
//! `--args` (Chromium switches, space separated), `--countries DE,US` (one per read, in
//! turn), `--mix light,heavy,challenge,cleared` (pages, in turn), `--real example.com,...`
//! (read these real sites over https instead), `--kill browser|renderer` (once half the
//! reads are done),
//! `--idle` (seconds the sessions sit), `--park` (seconds a session sits before it parks;
//! never if left out) and `--wake-deadline` (seconds a parked session may take to wake, 60
//! if left out).
//!
//! A reads or sessions row ends with its failures counted by cause; stderr gets each failure
//! in full. Reads and session commands wait for an [`stophium::Admission`] slot, `--per-core`
//! per core, as a pool's reads do.
//!
//! Run it as a user that is not root, so Chromium keeps its sandbox.

mod failures;
mod memory;
mod pages;
mod reads;
mod sessions;
mod site;

use std::env;
use std::io::{self, BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread;

use stophium::{Blocked, Launch, Read, Sizing};

type Error = Box<dyn std::error::Error + Send + Sync>;

/// What to run, from the command line.
#[derive(Debug, Clone)]
pub(crate) struct Bench {
    mode: String,
    header: bool,
    label: String,
    reads: usize,
    concurrency: usize,
    browsers: u32,
    per_read: u64,
    reserve: u64,
    retire_above: Option<u64>,
    per_core: u32,
    park: Option<u64>,
    block: Vec<Blocked>,
    /// Whether the pool blocks images, fonts and media when the browser can.
    heavy: bool,
    args: Vec<String>,
    countries: Vec<String>,
    mix: Vec<String>,
    real: Vec<String>,
    kill: Option<String>,
    sessions: usize,
    /// Reads or sessions to a browser; 3 reads, or what [`Sizing`] holds, when not given.
    contexts: Option<usize>,
    idle: u64,
    /// Seconds a parked session may take to wake, the wait for memory included.
    wake_deadline: u64,
}

/// The servers a run reads through.
pub(crate) struct Run {
    proxy: SocketAddr,
}

impl Bench {
    /// Reads at once on one browser.
    pub(crate) fn reads_per_browser(&self) -> usize {
        self.contexts.unwrap_or(3)
    }

    /// Sessions on one browser.
    pub(crate) fn sessions_per_browser(&self) -> usize {
        let sized = Sizing::for_this_machine(3, self.per_core).sessions_per_browser;
        self.contexts
            .unwrap_or_else(|| usize::try_from(sized).unwrap_or(1))
            .max(1)
    }

    fn parse(mut words: impl Iterator<Item = String>) -> Result<Self, Error> {
        let mut bench = Self {
            mode: words.next().unwrap_or_else(|| "reads".to_owned()),
            header: false,
            label: "today".to_owned(),
            reads: 200,
            concurrency: 50,
            browsers: 4,
            per_read: 128,
            reserve: 256,
            retire_above: None,
            per_core: 3,
            park: None,
            block: Vec::new(),
            heavy: true,
            args: Vec::new(),
            countries: list("DE,US,FR,JP"),
            mix: list("light,heavy,light,heavy,light,heavy,light,heavy,challenge,cleared"),
            real: Vec::new(),
            kill: None,
            sessions: 100,
            contexts: None,
            idle: 10,
            wake_deadline: 60,
        };
        while let Some(flag) = words.next() {
            let value = (flag != "--header").then(|| words.next()).flatten();
            bench.set(&flag, value)?;
        }
        Ok(bench)
    }

    fn set(&mut self, flag: &str, value: Option<String>) -> Result<(), Error> {
        if flag == "--header" {
            self.header = true;
            return Ok(());
        }
        let value = value.ok_or_else(|| format!("{flag} needs a value"))?;
        match flag {
            "--label" => self.label = value,
            "--reads" => self.reads = value.parse()?,
            "--concurrency" => self.concurrency = value.parse()?,
            "--browsers" => self.browsers = value.parse()?,
            "--per-read" => self.per_read = value.parse()?,
            "--reserve" => self.reserve = value.parse()?,
            "--retire-above" => self.retire_above = Some(value.parse()?),
            "--per-core" => self.per_core = value.parse()?,
            "--park" => self.park = Some(value.parse()?),
            "--block" => {
                self.heavy = value != "none";
                self.block = blocks(&value)?;
            }
            "--args" => self.args = value.split_whitespace().map(str::to_owned).collect(),
            "--countries" => self.countries = list(&value),
            "--mix" => self.mix = list(&value),
            "--real" => self.real = list(&value),
            "--kill" => self.kill = Some(value),
            "--sessions" => self.sessions = value.parse()?,
            "--contexts" => self.contexts = Some(value.parse()?),
            "--idle" => self.idle = value.parse()?,
            "--wake-deadline" => self.wake_deadline = value.parse()?,
            _ => return Err(format!("unknown flag {flag}").into()),
        }
        Ok(())
    }

    /// How each browser starts.
    pub(crate) fn launch(&self) -> Launch {
        Launch {
            block: self.block.clone(),
            args: self.args.clone(),
            ..Launch::default()
        }
    }

    /// Read number `index`: its page from the mix, or a real site, and its country in turn.
    pub(crate) fn read(&self, run: &Run, index: usize) -> Read {
        let url = if self.real.is_empty() {
            let page = pick(&self.mix, index);
            match page.as_str() {
                "cleared" => "http://challenge.test/?clears".to_owned(),
                page => format!("http://{page}.test/"),
            }
        } else {
            format!("https://{}/", pick(&self.real, index))
        };
        let country = pick(&self.countries, index);
        Read {
            url,
            proxy: Some(site::proxy_url(run.proxy)),
            timezone: Some(zone(&country).to_owned()),
            country: Some(country),
            ..Read::default()
        }
    }
}

fn list(text: &str) -> Vec<String> {
    text.split(',')
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn pick(items: &[String], index: usize) -> String {
    let at = index % items.len().max(1);
    items.get(at).cloned().unwrap_or_default()
}

fn zone(country: &str) -> &'static str {
    match country {
        "DE" => "Europe/Berlin",
        "FR" => "Europe/Paris",
        "JP" => "Asia/Tokyo",
        "GB" => "Europe/London",
        _ => "America/New_York",
    }
}

fn blocks(names: &str) -> Result<Vec<Blocked>, Error> {
    if names == "none" {
        return Ok(Vec::new());
    }
    list(names).iter().map(|name| blocked(name)).collect()
}

fn blocked(name: &str) -> Result<Blocked, Error> {
    Ok(match name {
        "ads" => Blocked::Ads,
        "trackers" => Blocked::Trackers,
        "annoyances" => Blocked::Annoyances,
        "fast" => Blocked::Fast,
        "images" => Blocked::Images,
        "fonts" => Blocked::Fonts,
        "media" => Blocked::Media,
        _ => return Err(format!("unknown block {name}").into()),
    })
}

const READS: &str = "| config | reads | at once | ok | failed | challenged | pages/s | p50 s | \
    p95 s | launches | peak in flight | peak PSS MB | processes | PSS MB per read | relay PSS MB | \
    proxy KB per read | failed by cause |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|";

const SESSIONS: &str = "| config | sessions | per browser | browsers | open | parked | load s | \
    PSS MB | processes | PSS MB per session | wake p50 s | relay PSS MB | failed by cause |\n\
    |---|---|---|---|---|---|---|---|---|---|---|---|---|";

/// Serves the site and its proxy, and writes the proxy's address once they listen.
fn serve_site(bench: &Bench, out: &mut impl Write) -> Result<(), Error> {
    let origin = site::origin()?;
    writeln!(out, "{}", site::proxy(origin, bench.real.clone())?)?;
    out.flush()?;
    loop {
        thread::park();
    }
}

/// This program serving the site in a process of its own, so its memory stays apart.
struct Served(Child);

impl Served {
    fn start(bench: &Bench) -> Result<(Self, Run), Error> {
        let mut child = Command::new(env::current_exe()?)
            .args(["site", "--real", &bench.real.join(",")])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut line = String::new();
        let stdout = child.stdout.take().ok_or("the site has no stdout")?;
        BufReader::new(stdout).read_line(&mut line)?;
        let proxy = line.trim().parse()?;
        Ok((Self(child), Run { proxy }))
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn run(bench: &Bench, out: &mut impl Write) -> Result<(), Error> {
    if bench.mode == "site" {
        return serve_site(bench, out);
    }
    let (_served, run) = Served::start(bench)?;
    let sessions = bench.mode == "sessions";
    if bench.header {
        writeln!(out, "{}", if sessions { SESSIONS } else { READS })?;
    }
    if sessions {
        sessions::run(bench, &run, out)
    } else {
        reads::run(bench, &run, out)
    }
}

fn main() -> ExitCode {
    let mut out = io::stdout().lock();
    let ran = Bench::parse(env::args().skip(1)).and_then(|bench| run(&bench, &mut out));
    match ran {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            writeln!(io::stderr().lock(), "scale: {error}").ok();
            ExitCode::FAILURE
        }
    }
}
