//! Many open sessions that sit idle: each a context with its page loaded, `contexts` to a
//! browser, held while memory is sampled.

use std::fs;
use std::io::Write;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use stophium::{Browser, BrowserContext, Context};

use crate::memory::{Sample, Sampler, megabytes};
use crate::{Bench, Error, Run};

/// Free memory below which no more sessions open, so the machine stays up.
const FLOOR: u64 = 1 << 30;

/// `MemAvailable` from `/proc/meminfo`, in bytes.
fn available() -> u64 {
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

/// What the threads holding sessions share: how many are open, and when to let go.
struct Hold<'run> {
    bench: &'run Bench,
    run: &'run Run,
    opened: Arc<AtomicU64>,
    loaded: Barrier,
    release: Barrier,
}

/// Opens `bench.sessions` sessions, waits `bench.idle` seconds, and writes one table row.
pub(crate) fn run(bench: &Bench, run: &Run, out: &mut impl Write) -> Result<(), Error> {
    let per_browser = bench.contexts.max(1);
    let browsers = bench.sessions.div_ceil(per_browser);
    let hold = Hold {
        bench,
        run,
        opened: Arc::new(AtomicU64::new(0)),
        loaded: Barrier::new(browsers + 1),
        release: Barrier::new(browsers + 1),
    };
    let started = Instant::now();
    thread::scope(|scope| {
        for first in (0..bench.sessions).step_by(per_browser) {
            let sessions = first..bench.sessions.min(first + per_browser);
            let hold = &hold;
            scope.spawn(move || hold.browser(sessions));
        }
        hold.loaded.wait();
        let took = started.elapsed();
        let sampler = Sampler::start(Arc::clone(&hold.opened), Duration::from_secs(1));
        thread::sleep(Duration::from_secs(bench.idle));
        let idle = sampler.finish();
        hold.release.wait();
        let last = idle.last().copied().unwrap_or_default();
        row(bench, took, last, out)
    })
}

impl Hold<'_> {
    /// Starts a browser, opens `sessions` in it, and holds them until released.
    fn browser(&self, sessions: Range<usize>) {
        let launched = Browser::launch(&self.bench.launch());
        let contexts: Vec<BrowserContext<'_>> = launched.as_ref().map_or_else(
            |_| Vec::new(),
            |browser| {
                sessions
                    .filter_map(|index| self.open(browser, index))
                    .collect()
            },
        );
        self.loaded.wait();
        self.release.wait();
        drop(contexts);
    }

    fn open<'browser>(
        &self,
        browser: &'browser Browser,
        index: usize,
    ) -> Option<BrowserContext<'browser>> {
        if available() < FLOOR {
            return None;
        }
        let read = self.bench.read(self.run, index);
        let context = browser.context(Context {
            proxy: read.proxy,
            timezone: read.timezone,
            ..Context::default()
        });
        let context = context.ok()?;
        context.read(&read.url, Duration::from_secs(60)).ok()?;
        self.opened.fetch_add(1, Ordering::SeqCst);
        Some(context)
    }
}

fn row(bench: &Bench, took: Duration, last: Sample, out: &mut impl Write) -> Result<(), Error> {
    let browsers = bench.sessions.div_ceil(bench.contexts.max(1));
    let open = last.busy.max(1);
    writeln!(
        out,
        "| {} | {} | {} | {browsers} | {} | {:.1} | {} | {} | {} | {} |",
        bench.label,
        bench.sessions,
        bench.contexts,
        last.busy,
        took.as_secs_f64(),
        megabytes(last.chrome),
        last.processes,
        megabytes(last.chrome / open),
        megabytes(last.own),
    )?;
    Ok(())
}
