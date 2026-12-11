//! What a pool may open, how long each step may take, and the machine's ceilings.

use std::fs;
use std::thread;
use std::time::Duration;

/// What a [`Pool`](super::Pool) may open and how long each step may take. The defaults are
/// Crawlee's.
#[derive(Debug, Clone)]
pub struct Options {
    /// Flags for every browser, as `stophium mcp` takes them: `--os windows`, `--block`,
    /// `--allow eval` or `--limit time=30s`, for instance. Not `--user-data-dir`: each browser
    /// keeps a profile of its own, removed as it closes, and a job's cookies live with its
    /// identity.
    pub flags: Vec<String>,
    /// Proxies, as `--proxy` takes them, that new identities take in turn. When empty, every
    /// browser uses the `--proxy` in `flags`, if any.
    pub proxies: Vec<String>,
    /// The most browsers open at once, counting retired ones that still run jobs.
    pub browsers: usize,
    /// The most jobs one browser runs at once, each in a browser context of its own.
    pub contexts: usize,
    /// A browser retires after this many jobs: it takes no new one and closes once its last
    /// one ends.
    pub jobs: usize,
    /// How long a browser may take to start, from its proxy's exit lookup to its record. One
    /// that takes longer is closed by the pool, and the job waits no longer for that.
    pub launch_timeout: Duration,
    /// How long opening a job's context may take, and closing it as the job ends. A browser
    /// that fails either retires; one that takes longer is killed at once, as Crawlee bounds
    /// each browser operation, and its other jobs' commands fail with `stophium.connection`.
    pub open_timeout: Duration,
    /// How long a job waits for room, the start of a browser for it included, before it fails
    /// with `stophium.timeout`.
    pub wait_timeout: Duration,
    /// A browser that runs no job for this long retires.
    pub idle: Duration,
    /// An identity retires once its error score reaches this. A bad job adds 1 and a good one
    /// takes 0.5 off; a job is bad once a page it loaded showed a bot challenge that did not
    /// clear, or came with status 401, 403 or 429.
    pub max_errors: f64,
    /// An identity retires after this many jobs.
    pub max_uses: u32,
    /// The most identities kept between their jobs; one whose job runs is kept besides them.
    /// Past it, the one whose last job ended longest ago is forgotten.
    pub identities: usize,
    /// No browser starts beyond the first while more than this share of the machine's memory
    /// is in use.
    pub max_memory: Option<f64>,
    /// No browser starts beyond the first while the one-minute load average per CPU is above
    /// this.
    pub max_cpu: Option<f64>,
}

impl Default for Options {
    /// Crawlee's defaults: 20 contexts a browser, retired after 100 jobs or 10 seconds idle,
    /// 15 seconds to start a browser or open a context, an identity retired at an error score
    /// of 3 or after 50 jobs, at most 1,000 identities, and no new browser past 90% of memory
    /// or 95% of the CPUs. Crawlee waits for room without end; a job here waits a minute.
    fn default() -> Self {
        Self {
            flags: Vec::new(),
            proxies: Vec::new(),
            browsers: usize::MAX,
            contexts: 20,
            jobs: 100,
            launch_timeout: Duration::from_secs(15),
            open_timeout: Duration::from_secs(15),
            wait_timeout: Duration::from_mins(1),
            idle: Duration::from_secs(10),
            max_errors: 3.0,
            max_uses: 50,
            identities: 1_000,
            max_memory: Some(0.9),
            max_cpu: Some(0.95),
        }
    }
}

impl Options {
    /// Whether the machine is past a ceiling: memory in use from `/proc/meminfo`, or the
    /// one-minute load average per CPU from `/proc/loadavg`. Unknown counts as below.
    pub(super) fn overloaded(&self) -> bool {
        let megabytes = |kb: u64| u32::try_from(kb >> 10).ok().map(f64::from);
        let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let total = crate::limit::kb(&meminfo, "MemTotal:").and_then(megabytes);
        let free = crate::limit::kb(&meminfo, "MemAvailable:").and_then(megabytes);
        let memory = total.zip(free).map(|(total, free)| 1.0 - free / total);
        let loadavg = fs::read_to_string("/proc/loadavg").unwrap_or_default();
        let load = loadavg
            .split_whitespace()
            .next()
            .and_then(|load| load.parse::<f64>().ok());
        let cpus = thread::available_parallelism().ok();
        let cpus = cpus
            .and_then(|cpus| u32::try_from(cpus.get()).ok())
            .map(f64::from);
        let cpu = load.zip(cpus).map(|(load, cpus)| load / cpus);
        let past = |used: Option<f64>, ceiling: Option<f64>| {
            used.zip(ceiling)
                .is_some_and(|(used, ceiling)| used > ceiling)
        };
        past(memory, self.max_memory) || past(cpu, self.max_cpu)
    }
}
