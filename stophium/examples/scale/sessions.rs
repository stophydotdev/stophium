//! Many sessions that sit idle: each a [`Session`] with its page loaded, `contexts` to a
//! browser, held while memory is sampled. With `--park`, a session idle that long parks, so
//! it holds only its cookies, localStorage and address; each is woken at the end and timed.

use std::fs;
use std::io::Write;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use stophium::{Browser, Context, Session};

use crate::memory::{Sample, Sampler, megabytes};
use crate::{Bench, Error, Run};

/// Free memory below which no more sessions open, so the machine stays up.
const FLOOR: u64 = 256 << 20;

/// How often an idle browser's sessions are checked for parking.
const PARK_CHECK: Duration = Duration::from_millis(500);

/// How long a session may take to read or wake.
const DEADLINE: Duration = Duration::from_secs(60);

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

/// What the threads holding sessions share: how many are open and parked, when to let go,
/// and how long each took to wake.
struct Hold<'run> {
    bench: &'run Bench,
    run: &'run Run,
    opened: Arc<AtomicU64>,
    parked: AtomicU64,
    loaded: Barrier,
    release: AtomicBool,
    wakes: Mutex<Vec<Duration>>,
}

/// Opens `bench.sessions` sessions, waits `bench.idle` seconds, wakes them, and writes one
/// table row.
pub(crate) fn run(bench: &Bench, run: &Run, out: &mut impl Write) -> Result<(), Error> {
    let per_browser = bench.contexts.max(1);
    let browsers = bench.sessions.div_ceil(per_browser);
    let hold = Hold {
        bench,
        run,
        opened: Arc::new(AtomicU64::new(0)),
        parked: AtomicU64::new(0),
        loaded: Barrier::new(browsers + 1),
        release: AtomicBool::new(false),
        wakes: Mutex::new(Vec::new()),
    };
    let started = Instant::now();
    let (took, last) = thread::scope(|scope| {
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
        hold.release.store(true, Ordering::SeqCst);
        (took, idle.last().copied().unwrap_or_default())
    });
    let mut wakes = hold
        .wakes
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    wakes.sort();
    let wake = wakes.get(wakes.len() / 2).copied();
    let parked = hold.parked.load(Ordering::SeqCst);
    let measured = Measured {
        took,
        last,
        parked,
        wake,
    };
    row(bench, &measured, out)
}

impl Hold<'_> {
    /// Starts a browser, opens `sessions` in it, parks the idle ones until released, then
    /// wakes each.
    fn browser(&self, sessions: Range<usize>) {
        let Ok(browser) = Browser::launch(&self.bench.launch()) else {
            self.loaded.wait();
            return;
        };
        let mut open: Vec<Session<'_>> = Vec::new();
        for index in sessions {
            self.park_idle(&mut open);
            open.extend(self.open(&browser, index));
        }
        self.loaded.wait();
        while !self.release.load(Ordering::SeqCst) {
            self.park_idle(&mut open);
            thread::sleep(PARK_CHECK);
        }
        for session in open.iter_mut().filter(|session| session.parked()) {
            self.wake(session);
        }
    }

    fn wake(&self, session: &mut Session<'_>) {
        let started = Instant::now();
        if session.wake(DEADLINE).is_ok() {
            let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            wakes.push(started.elapsed());
        }
    }

    fn park_idle(&self, open: &mut [Session<'_>]) {
        if self.bench.park.is_none() {
            return;
        }
        let live = open.iter_mut().filter(|session| !session.parked());
        let parked = live
            .filter_map(|session| session.park_if_idle().ok())
            .filter(|parked| *parked);
        let parked = u64::try_from(parked.count()).unwrap_or(0);
        self.parked.fetch_add(parked, Ordering::SeqCst);
    }

    fn open<'browser>(
        &self,
        browser: &'browser Browser,
        index: usize,
    ) -> Option<Session<'browser>> {
        if available() < FLOOR {
            return None;
        }
        let read = self.bench.read(self.run, index);
        let park = Duration::from_secs(self.bench.park.unwrap_or(u64::MAX));
        let mut session = browser.session(
            Context {
                proxy: read.proxy,
                timezone: read.timezone,
                ..Context::default()
            },
            park,
        );
        session.read(&read.url, DEADLINE).ok()?;
        self.opened.fetch_add(1, Ordering::SeqCst);
        Some(session)
    }
}

/// What a sessions run measured.
struct Measured {
    took: Duration,
    last: Sample,
    parked: u64,
    wake: Option<Duration>,
}

fn row(bench: &Bench, held: &Measured, out: &mut impl Write) -> Result<(), Error> {
    let browsers = bench.sessions.div_ceil(bench.contexts.max(1));
    let last = held.last;
    let open = last.busy.max(1);
    let wake = held.wake.map_or_else(
        || "-".to_owned(),
        |wake| format!("{:.2}", wake.as_secs_f64()),
    );
    writeln!(
        out,
        "| {} | {} | {} | {browsers} | {} | {} | {:.1} | {} | {} | {} | {wake} | {} |",
        bench.label,
        bench.sessions,
        bench.contexts,
        last.busy,
        held.parked,
        held.took.as_secs_f64(),
        megabytes(last.chrome),
        last.processes,
        megabytes(last.chrome / open),
        megabytes(last.own),
    )?;
    Ok(())
}
