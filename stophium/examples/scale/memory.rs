//! What the browsers hold, as proportional set size: each page a process shares with others
//! counts once, split between them, where RSS would count it in every process.

use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// One look at memory: PSS of every Chromium process and of this process, in bytes, and the
/// reads or sessions running then.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Sample {
    pub(crate) chrome: u64,
    pub(crate) own: u64,
    pub(crate) processes: usize,
    pub(crate) busy: u64,
}

/// Counts the reads or sessions running now.
pub(crate) type Busy = Box<dyn Fn() -> u64 + Send>;

/// Samples memory every `every` until dropped.
pub(crate) struct Sampler {
    samples: Arc<Mutex<Vec<Sample>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Sampler {
    /// Samples every `every`, with `busy` telling how many reads or sessions run.
    pub(crate) fn start(busy: Busy, every: Duration) -> Self {
        let samples = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (kept, stopped) = (Arc::clone(&samples), Arc::clone(&stop));
        let thread = thread::spawn(move || keep_sampling(&busy, &kept, &stopped, every));
        Self {
            samples,
            stop,
            thread: Some(thread),
        }
    }

    /// Stops sampling and returns every sample.
    pub(crate) fn finish(mut self) -> Vec<Sample> {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
        let samples = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        samples.clone()
    }
}

fn keep_sampling(busy: &Busy, kept: &Mutex<Vec<Sample>>, stop: &AtomicBool, every: Duration) {
    while !stop.load(Ordering::SeqCst) {
        let next = Instant::now() + every;
        let mut sample = now();
        sample.busy = busy();
        kept.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sample);
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// Memory now.
pub(crate) fn now() -> Sample {
    let chrome = browsers();
    Sample {
        chrome: chrome.iter().map(|pid| pss(*pid)).sum(),
        own: pss(std::process::id()),
        processes: chrome.len(),
        busy: 0,
    }
}

/// Every process below this one: the browsers it started and their helpers.
pub(crate) fn browsers() -> Vec<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let pids = fs::read_dir("/proc").into_iter().flatten().flatten();
    for pid in pids.filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok()) {
        if let Some(parent) = stat(pid, 1).and_then(|field| field.parse().ok()) {
            children.entry(parent).or_default().push(pid);
        }
    }
    let mut found = Vec::new();
    let mut todo = children.remove(&std::process::id()).unwrap_or_default();
    todo.retain(|pid| !runs_with(*pid, "\0site\0"));
    while let Some(pid) = todo.pop() {
        found.push(pid);
        todo.extend(children.remove(&pid).unwrap_or_default());
    }
    found
}

/// Field `index` of `/proc/<pid>/stat` after the name: 0 is the state, 1 the parent.
fn stat(pid: u32, index: usize) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields = stat.rsplit_once(')')?.1;
    fields.split_whitespace().nth(index).map(str::to_owned)
}

/// Proportional set size of `pid`, in bytes; 0 once it is gone.
pub(crate) fn pss(pid: u32) -> u64 {
    let rollup = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    let line = rollup.lines().find_map(|line| line.strip_prefix("Pss:"));
    let kb = line.and_then(|line| {
        line.trim()
            .trim_end_matches("kB")
            .trim()
            .parse::<u64>()
            .ok()
    });
    kb.unwrap_or(0) * 1024
}

/// Whether `pid` runs with `text` in its command line.
pub(crate) fn runs_with(pid: u32, text: &str) -> bool {
    let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    line.windows(text.len()).any(|part| part == text.as_bytes())
}

/// The browser processes: the ones started with a DevTools port, not their helpers.
pub(crate) fn main_processes() -> Vec<u32> {
    let all = browsers();
    all.into_iter()
        .filter(|pid| runs_with(*pid, "--remote-debugging-port") && !runs_with(*pid, "--type="))
        .collect()
}

/// `MemAvailable` from `/proc/meminfo`, in bytes.
pub(crate) fn available() -> u64 {
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let line = info
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"));
    let kb = line.and_then(|line| {
        line.trim()
            .trim_end_matches("kB")
            .trim()
            .parse::<u64>()
            .ok()
    });
    kb.unwrap_or(0) * 1024
}

/// Megabytes, rounded.
pub(crate) fn megabytes(bytes: u64) -> u64 {
    (bytes + (1 << 19)) >> 20
}
