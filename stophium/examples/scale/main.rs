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
//! `--label`, `--browsers` (per device and country), `--per-read` and `--reserve` (MB),
//! `--block fast,images` (a comma list of [`stophium::Blocked`] names, for the pool's reads and
//! every session), `--whole` (reads load whole pages), `--args` (Chromium
//! switches, space separated), `--countries DE,US` (one per read, in turn), `--mix
//! light,heavy,challenge,cleared` (pages, in turn), `--real example.com,...` (read these real
//! sites over https instead), `--kill browser|renderer` (once half the reads are done),
//! `--contexts` (reads or sessions to a browser at once), `--cap` (the pool's reads at once,
//! `--concurrency` when left out), `--memory` (MB the pool may take of what is free now, for
//! a machine of that size: it sets `--reserve` to the rest) and `--idle` (seconds the sessions sit).
//!
//! Run it as a user that is not root, so Chromium keeps its sandbox.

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

use stophium::{Blocked, Launch, Read};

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
    block: Vec<Blocked>,
    args: Vec<String>,
    countries: Vec<String>,
    mix: Vec<String>,
    real: Vec<String>,
    kill: Option<String>,
    sessions: usize,
    contexts: usize,
    cap: Option<u32>,
    memory: Option<u64>,
    whole: bool,
    idle: u64,
}

/// The servers a run reads through.
pub(crate) struct Run {
    proxy: SocketAddr,
}

impl Bench {
    fn parse(mut words: impl Iterator<Item = String>) -> Result<Self, Error> {
        let mut bench = Self {
            mode: words.next().unwrap_or_else(|| "reads".to_owned()),
            header: false,
            label: "today".to_owned(),
            reads: 200,
            concurrency: 50,
            browsers: 4,
            per_read: 512,
            reserve: 1024,
            block: Vec::new(),
            args: Vec::new(),
            countries: list("DE,US,FR,JP"),
            mix: list("light,heavy,light,heavy,light,heavy,light,heavy,challenge,cleared"),
            real: Vec::new(),
            kill: None,
            sessions: 100,
            contexts: 1,
            cap: None,
            memory: None,
            whole: false,
            idle: 10,
        };
        while let Some(flag) = words.next() {
            let switch = flag == "--header" || flag == "--whole";
            let value = (!switch).then(|| words.next()).flatten();
            bench.set(&flag, value)?;
        }
        Ok(bench)
    }

    fn set(&mut self, flag: &str, value: Option<String>) -> Result<(), Error> {
        if flag == "--header" || flag == "--whole" {
            self.header |= flag == "--header";
            self.whole |= flag == "--whole";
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
            "--block" => self.block = blocks(&value)?,
            "--args" => self.args = value.split_whitespace().map(str::to_owned).collect(),
            "--countries" => self.countries = list(&value),
            "--mix" => self.mix = list(&value),
            "--real" => self.real = list(&value),
            "--kill" => self.kill = Some(value),
            "--sessions" => self.sessions = value.parse()?,
            "--contexts" => self.contexts = value.parse()?,
            "--cap" => self.cap = Some(value.parse()?),
            "--memory" => self.memory = Some(value.parse()?),
            "--idle" => self.idle = value.parse()?,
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
            block: !self.whole,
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
    proxy KB per read |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|";

const SESSIONS: &str = "| config | sessions | per browser | browsers | open | load s | PSS MB | \
    processes | PSS MB per session | relay PSS MB |\n|---|---|---|---|---|---|---|---|---|---|";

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
