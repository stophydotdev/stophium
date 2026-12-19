//! Many one-off reads at once through a [`Pool`]: throughput, read times, memory, and what a
//! browser or renderer killed halfway through takes down.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use stophium::{Pool, Read, Settings};

use crate::memory::{self, Sample, Sampler, megabytes};
use crate::{Bench, Error, Run};

/// What one read did.
struct Done {
    took: Duration,
    ok: bool,
    challenged: bool,
    bytes: u64,
    /// Why it failed: its code and the start of its message.
    failure: Option<String>,
}

/// What the reading threads share.
struct Shared<'run> {
    bench: &'run Bench,
    run: &'run Run,
    pool: Pool,
    next: AtomicUsize,
    busy: Arc<AtomicU64>,
    done: Mutex<Vec<Done>>,
}

/// What a whole run measured.
struct Tally {
    done: Vec<Done>,
    elapsed: Duration,
    launches: u64,
    samples: Vec<Sample>,
}

/// Runs `bench.reads` reads, `bench.concurrency` at once, and writes one table row.
pub(crate) fn run(bench: &Bench, run: &Run, out: &mut impl Write) -> Result<(), Error> {
    let shared = Shared {
        bench,
        run,
        pool: Pool::new(bench.settings()),
        next: AtomicUsize::new(0),
        busy: Arc::new(AtomicU64::new(0)),
        done: Mutex::new(Vec::with_capacity(bench.reads)),
    };
    let sampler = Sampler::start(Arc::clone(&shared.busy), Duration::from_millis(500));
    let started = Instant::now();
    thread::scope(|scope| {
        if let Some(target) = bench.kill.as_deref() {
            scope.spawn(|| kill_halfway(target, &shared.done, bench.reads));
        }
        for _ in 0..bench.concurrency {
            scope.spawn(|| shared.work());
        }
    });
    let tally = Tally {
        elapsed: started.elapsed(),
        samples: sampler.finish(),
        launches: shared.pool.status().started,
        done: shared
            .done
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner),
    };
    tally.row(bench, out)
}

impl Shared<'_> {
    fn work(&self) {
        let claim = || {
            Some(self.next.fetch_add(1, Ordering::SeqCst)).filter(|index| *index < self.bench.reads)
        };
        while let Some(index) = claim() {
            let read = self.bench.read(self.run, index);
            self.busy.fetch_add(1, Ordering::SeqCst);
            let finished = read_once(&self.pool, &read);
            self.busy.fetch_sub(1, Ordering::SeqCst);
            let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
            done.push(finished);
        }
    }
}

fn read_once(pool: &Pool, read: &Read) -> Done {
    let started = Instant::now();
    let outcome = pool.read(read);
    let took = started.elapsed();
    let ok = outcome.is_ok();
    let failure = outcome.as_ref().err().map(|failure| {
        let text = failure.to_string();
        writeln!(io::stderr().lock(), "failed: {text}").ok();
        let first = text.lines().next().unwrap_or_default();
        let message = first.split_once(": ").map_or(first, |(_, message)| message);
        cause(message, failure.code())
    });
    let challenged = outcome
        .as_ref()
        .is_ok_and(|outcome| outcome.page.challenge.is_some());
    let bytes = outcome.map_or(0, |outcome| outcome.bytes.total());
    Done {
        took,
        ok,
        challenged,
        bytes,
        failure,
    }
}

/// A failure's kind: its code and its message up to the first detail that differs between
/// reads, such as an address or a count.
fn cause(message: &str, code: &str) -> String {
    let words: Vec<&str> = message
        .split_whitespace()
        .take_while(|word| !word.contains(|c: char| c.is_ascii_digit() || c == '/'))
        .take(8)
        .collect();
    format!("{code}: {}", words.join(" ").trim_end_matches(':'))
}

/// Once half the reads finished, kills one browser, or one renderer, with SIGKILL.
fn kill_halfway(target: &str, done: &Mutex<Vec<Done>>, reads: usize) {
    while done.lock().unwrap_or_else(PoisonError::into_inner).len() < reads / 2 {
        thread::sleep(Duration::from_millis(50));
    }
    let victims = if target == "renderer" {
        let all = memory::browsers();
        all.into_iter()
            .filter(|pid| memory::runs_with(*pid, "--type=renderer"))
            .collect()
    } else {
        memory::main_processes()
    };
    let victim = victims.into_iter().max_by_key(|pid| memory::pss(*pid));
    let victim = victim.and_then(|pid| i32::try_from(pid).ok());
    if let Some(pid) = victim.and_then(Pid::from_raw) {
        kill_process(pid, Signal::KILL).ok();
    }
}

fn percentile(sorted: &[Duration], share: usize) -> f64 {
    let index = (sorted.len() * share / 100).min(sorted.len().saturating_sub(1));
    sorted.get(index).map_or(0.0, Duration::as_secs_f64)
}

impl Tally {
    /// Failures counted by cause, the commonest first.
    fn causes(&self) -> String {
        let mut counted: BTreeMap<&str, usize> = BTreeMap::new();
        for failure in self.done.iter().filter_map(|read| read.failure.as_deref()) {
            *counted.entry(failure).or_default() += 1;
        }
        let mut causes: Vec<(&str, usize)> = counted.into_iter().collect();
        causes.sort_by_key(|(_, count)| Reverse(*count));
        let causes: Vec<String> = causes
            .iter()
            .map(|(cause, count)| format!("{count}× {cause}"))
            .collect();
        causes.join("; ")
    }

    /// PSS per read in flight, the median over the samples taken while the most ran.
    fn per_read(&self) -> u64 {
        let busiest = self
            .samples
            .iter()
            .map(|sample| sample.busy)
            .max()
            .unwrap_or(0);
        let near = self
            .samples
            .iter()
            .filter(|sample| sample.busy * 10 >= busiest * 9);
        let mut each: Vec<u64> = near
            .filter(|sample| sample.busy > 0)
            .map(|sample| sample.chrome / sample.busy)
            .collect();
        each.sort_unstable();
        each.get(each.len() / 2).copied().unwrap_or(0)
    }

    fn row(&self, bench: &Bench, out: &mut impl Write) -> Result<(), Error> {
        let mut times: Vec<Duration> = self
            .done
            .iter()
            .filter(|read| read.ok)
            .map(|read| read.took)
            .collect();
        times.sort();
        let ok = times.len();
        let failed = self.done.len() - ok;
        let challenged = self.done.iter().filter(|read| read.challenged).count();
        let bytes: u64 = self.done.iter().map(|read| read.bytes).sum();
        let per_read_bytes = bytes / u64::try_from(ok.max(1))?;
        let peak = self.samples.iter().max_by_key(|sample| sample.chrome);
        let peak = peak.copied().unwrap_or_default();
        let busiest = self
            .samples
            .iter()
            .map(|sample| sample.busy)
            .max()
            .unwrap_or(0);
        let rate = f64::from(u32::try_from(ok)?) / self.elapsed.as_secs_f64();
        writeln!(
            out,
            "| {} | {} | {} | {ok} | {failed} | {challenged} | {rate:.2} | {:.2} | {:.2} | \
             {} | {busiest} | {} | {} | {} | {} | {} | {} |",
            bench.label,
            bench.reads,
            bench.concurrency,
            percentile(&times, 50),
            percentile(&times, 95),
            self.launches,
            megabytes(peak.chrome),
            peak.processes,
            megabytes(self.per_read()),
            megabytes(peak.own),
            per_read_bytes >> 10,
            self.causes(),
        )?;
        Ok(())
    }
}

impl Bench {
    /// The pool settings this bench asks for.
    pub(crate) fn settings(&self) -> Settings {
        Settings {
            launch: self.launch(),
            browsers: self.browsers,
            contexts: u32::try_from(self.contexts).unwrap_or(u32::MAX),
            per_core: self.per_core,
            retire_above: self.retire_above.map(|megabytes| megabytes << 20),
            per_read: self.per_read << 20,
            reserve: self.reserve << 20,
            ..Settings::default()
        }
    }
}
