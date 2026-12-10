//! Times `stophium_block_matches`, the call the browser makes for every request, and counts
//! the heap allocations each call makes. Compiles the lists into an engine file and opens it
//! the way the browser does.
//!
//! ```text
//! cargo run --release -p stophium-block --example bench -- \
//!     [--views 8] [--interleave] [--warm] [--rounds 7] [--urls capture.tsv] \
//!     easylist.txt easyprivacy.txt
//! ```
//!
//! Prints one line per round (nanoseconds and allocations per call), the median and slowest
//! round, per-call percentiles, and a checksum of every answer so two builds can be shown to
//! block the same requests. Each pass runs on a new thread, so answers the library keeps per
//! thread help only with requests that come back within one pass, as in a browser. `--warm`
//! first asks about every request with `#warm` added to its URL on the same thread, so the
//! timed pass finds the thread's kept answers full of other requests, as a busy browser would.

mod corpus;

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::CString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use stophium_block::{stophium_block_matches, stophium_block_open};

struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

#[expect(unsafe_code, reason = "a global allocator is an unsafe trait")]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

struct Options {
    views: usize,
    interleave: bool,
    warm: bool,
    rounds: usize,
    urls: Option<String>,
    lists: Vec<String>,
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        views: 8,
        interleave: false,
        warm: false,
        rounds: 7,
        urls: None,
        lists: Vec::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || {
            let value = args.next().ok_or(format!("{arg} needs a value"))?;
            value.parse().map_err(|_| format!("{arg}: not a number"))
        };
        match arg.as_str() {
            "--views" => options.views = number()?,
            "--rounds" => options.rounds = number()?,
            "--urls" => options.urls = args.next(),
            "--interleave" => options.interleave = true,
            "--warm" => options.warm = true,
            _ => options.lists.push(arg),
        }
    }
    Ok(options)
}

struct Asked {
    url: CString,
    source: CString,
    kind: CString,
}

/// Nanoseconds with three decimals, from picoseconds.
fn ns(picos: u128) -> String {
    format!("{}.{:03}", picos / 1000, picos % 1000)
}

fn main() -> ExitCode {
    match bench() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            writeln!(io::stderr().lock(), "bench: {error}").ok();
            ExitCode::FAILURE
        }
    }
}

/// An engine from `stophium_block_open`, which lives for the rest of the process.
#[derive(Clone, Copy)]
struct Opened(*const Engine);

#[expect(
    unsafe_code,
    reason = "one thread at a time asks the engine, which is never freed"
)]
unsafe impl Send for Opened {}

#[expect(
    unsafe_code,
    reason = "one thread at a time asks the engine, which is never freed"
)]
unsafe impl Sync for Opened {}

/// Runs `pass` on a new thread, which starts with nothing kept.
fn fresh<T: Send>(pass: impl FnOnce() -> T + Send) -> Result<T, String> {
    std::thread::scope(|scope| scope.spawn(pass).join()).map_err(|_| "a pass panicked".to_owned())
}

/// Compiles the lists into an engine file and opens it through the C ABI.
fn engine(texts: &[String]) -> Result<Opened, String> {
    let mut set = FilterSet::new(false);
    for text in texts {
        set.add_filter_list(text.clone(), ParseOptions::default());
    }
    let path = std::env::temp_dir().join(format!("stophium-block-bench-{}", std::process::id()));
    let compiled = Engine::new_with_filter_set(set).serialize();
    std::fs::write(&path, compiled).map_err(|error| error.to_string())?;
    let c_path = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    #[expect(
        unsafe_code,
        reason = "the bench calls the library as the browser does"
    )]
    let engine = unsafe { stophium_block_open(c_path.as_ptr()) };
    std::fs::remove_file(&path).ok();
    (!engine.is_null())
        .then_some(Opened(engine))
        .ok_or_else(|| "the engine did not open".to_owned())
}

fn matches(engine: Opened, ask: &Asked) -> bool {
    let (url, source, kind) = (ask.url.as_ptr(), ask.source.as_ptr(), ask.kind.as_ptr());
    #[expect(
        unsafe_code,
        reason = "the bench calls the library as the browser does"
    )]
    unsafe {
        stophium_block_matches(engine.0, url, source, kind)
    }
}

fn asked(options: &Options, texts: &[String]) -> Result<Vec<Asked>, String> {
    let asks = match &options.urls {
        Some(urls) => corpus::read(urls).map_err(|error| format!("{urls}: {error}"))?,
        None => corpus::views(
            options.views,
            options.interleave,
            &corpus::list_hosts(texts),
        ),
    };
    let c = |text: &str| CString::new(text).map_err(|error| error.to_string());
    let ask = |ask: &corpus::Ask| {
        let (url, source, kind) = (c(&ask.url)?, c(&ask.source)?, c(ask.kind)?);
        Ok(Asked { url, source, kind })
    };
    asks.iter().map(ask).collect()
}

fn bench() -> Result<(), String> {
    let options = options()?;
    let read = |path: &String| std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"));
    let texts: Vec<String> = options.lists.iter().map(read).collect::<Result<_, _>>()?;
    let engine = engine(&texts)?;
    let asked = asked(&options, &texts)?;
    let calls = u128::try_from(asked.len())
        .map_err(|e| e.to_string())?
        .max(1);
    let mut out = io::stdout().lock();
    let mut write = |line: String| writeln!(out, "{line}").map_err(|error| error.to_string());
    let (blocked, answers) = fresh(|| {
        let (mut blocked, mut answers) = (0, DefaultHasher::new());
        for ask in &asked {
            let block = matches(engine, ask);
            blocked += usize::from(block);
            block.hash(&mut answers);
        }
        (blocked, answers.finish())
    })?;
    write(format!(
        "calls={} blocked={blocked} answers={answers:016x}",
        asked.len()
    ))?;
    let warm = if options.warm {
        warmed(&asked)?
    } else {
        Vec::new()
    };
    let mut rounds = Vec::new();
    for round in 0..options.rounds {
        let (hits, picos, made) = fresh(|| {
            asked_about(engine, &warm);
            let allocations = ALLOCATIONS.load(Ordering::Relaxed);
            let started = Instant::now();
            let hits = asked.iter().filter(|ask| matches(engine, ask)).count();
            let picos = started.elapsed().as_nanos() * 1000 / calls;
            let made = ALLOCATIONS.load(Ordering::Relaxed) - allocations;
            (hits, picos, made)
        })?;
        let made = u128::from(made);
        let per_call = format!("{}.{:02}", made / calls, made * 100 / calls % 100);
        let line = format!("ns_per_call={} allocations_per_call={per_call}", ns(picos));
        write(format!("round={round} {line} blocked={hits}"))?;
        rounds.push(picos);
    }
    rounds.sort_unstable();
    let median = ns(rounds.get(rounds.len() / 2).copied().unwrap_or_default());
    let slowest = ns(rounds.last().copied().unwrap_or_default());
    write(format!(
        "median_ns_per_call={median} slowest_round_ns_per_call={slowest}"
    ))?;
    write(fresh(|| {
        asked_about(engine, &warm);
        percentiles(engine, &asked)
    })?)
}

/// The same requests with `#warm` after each URL: new to the thread, as long as the others.
fn warmed(asked: &[Asked]) -> Result<Vec<Asked>, String> {
    let warm = |ask: &Asked| {
        let url = [ask.url.as_bytes(), b"#warm"].concat();
        let url = CString::new(url).map_err(|error| error.to_string())?;
        let (source, kind) = (ask.source.clone(), ask.kind.clone());
        Ok(Asked { url, source, kind })
    };
    asked.iter().map(warm).collect()
}

fn asked_about(engine: Opened, asked: &[Asked]) {
    for ask in asked {
        std::hint::black_box(matches(engine, ask));
    }
}

/// Each call timed on its own, at the 50th, 95th and 99th percentile.
fn percentiles(engine: Opened, asked: &[Asked]) -> String {
    let time = |ask| {
        let started = Instant::now();
        std::hint::black_box(matches(engine, ask));
        started.elapsed().as_nanos()
    };
    let mut each: Vec<u128> = asked.iter().map(time).collect();
    each.sort_unstable();
    let at = |share: usize| {
        each.get(each.len() * share / 100)
            .copied()
            .unwrap_or_default()
    };
    format!("per_call_ns p50={} p95={} p99={}", at(50), at(95), at(99))
}
