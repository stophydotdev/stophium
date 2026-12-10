//! Brave's adblock engine behind a C ABI. The browser process loads this library, opens the
//! engine file that `stophium --block` compiled with the same `adblock` version, and asks it
//! about each request. Built from the CLI's workspace, so both always share one version.

use std::cell::RefCell;
use std::ffi::{CStr, c_char};
use std::fs;
use std::path::Path;

use adblock::Engine;
use adblock::request::Request;
use adblock::url_parser::{RequestUrl, parse_url};

/// Reads the engine file at `path`. `None` when the file is missing or another `adblock`
/// version wrote it.
#[must_use]
pub fn open(path: &Path) -> Option<Engine> {
    let mut engine = Engine::default();
    engine.deserialize(&fs::read(path).ok()?).ok()?;
    Some(engine)
}

/// Whether the engine blocks a request for `url` made by a page at `source`. `kind` is the
/// request type in filter-list terms: `document`, `subdocument`, `script`, `image`, ...
#[must_use]
pub fn blocks(engine: &Engine, url: &str, source: &str, kind: &str) -> bool {
    request(url, source, kind)
        .is_some_and(|request| engine.check_network_request(&request).should_block())
}

/// The page origin a thread asked about last, with its host and registrable domain once
/// parsed: a page's requests come one after another, so its origin is parsed once, not once
/// per request.
struct Source {
    text: String,
    parsed: Option<(String, String)>,
}

thread_local! {
    static SOURCE: RefCell<Source> = const {
        RefCell::new(Source { text: String::new(), parsed: None })
    };
}

/// The request `Request::new` builds, with the source's host and domain kept from the call
/// before when the source is the same. `Request::preparsed` keeps the normalised URL where
/// `Request::new` keeps the one it was given, which only changes the URL a `removeparam` rule
/// rewrites, never whether a request is blocked. A URL whose scheme `preparsed` would read
/// differently goes through `Request::new`.
fn request(url: &str, source: &str, kind: &str) -> Option<Request> {
    let parsed = parse_url(url)?;
    let scheme = parsed.url.find(':').unwrap_or(0);
    if parsed.url.get(..scheme) != Some(parsed.schema()) {
        return Request::new(url, source, kind, "GET").ok();
    }
    SOURCE.with_borrow_mut(|last| {
        if last.text != source {
            last.text.clear();
            last.text.push_str(source);
            last.parsed = parse_url(source).as_ref().map(host_and_domain);
        }
        let (host, third_party) = last.parsed.as_ref().map_or(("", true), |(host, domain)| {
            (host.as_str(), domain != parsed.domain())
        });
        let (url, hostname) = (&parsed.url, parsed.hostname());
        Some(Request::preparsed(
            url,
            hostname,
            host,
            kind,
            third_party,
            "GET",
        ))
    })
}

fn host_and_domain(page: &RequestUrl) -> (String, String) {
    (page.hostname().to_owned(), page.domain().to_owned())
}

/// Opens the engine file at `path` for the rest of the process. Null when it cannot be read.
///
/// # Safety
///
/// `path` is a NUL-terminated string that stays valid during the call.
#[expect(unsafe_code, reason = "the browser calls in through the C ABI")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stophium_block_open(path: *const c_char) -> *const Engine {
    let path = unsafe { CStr::from_ptr(path) }.to_str().ok();
    let engine = path.and_then(|path| open(Path::new(path)));
    engine.map_or(std::ptr::null(), |engine| Box::leak(Box::new(engine)))
}

/// Whether `engine` blocks the request. False for text that is not UTF-8.
///
/// Ask from one thread only: the engine is `adblock`'s single-threaded one, whose regex cache
/// is a `RefCell`, so two threads asking at once abort the browser. Chromium asks on its UI
/// thread alone, where `WillCreateURLLoaderFactory` runs and the proxy binds its receivers;
/// `block.cc` checks that in builds with DCHECKs.
///
/// # Safety
///
/// `engine` came from [`stophium_block_open`] and is not null; the strings are NUL-terminated
/// and stay valid during the call.
#[expect(unsafe_code, reason = "the browser calls in through the C ABI")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stophium_block_matches(
    engine: *const Engine,
    url: *const c_char,
    source: *const c_char,
    kind: *const c_char,
) -> bool {
    let text = |text| unsafe { CStr::from_ptr(text) }.to_str();
    match (text(url), text(source), text(kind)) {
        (Ok(url), Ok(source), Ok(kind)) => kept_answer(unsafe { &*engine }, url, source, kind),
        _ => false,
    }
}

/// How many answers each thread keeps, one in each slot, picked by a hash of the request.
const KEPT: usize = 1024;

/// The longest URL and origin, together, whose answer is kept. Longer ones, such as `data:`
/// URLs, are rare and would keep their bytes for the life of the thread.
const LONGEST_KEPT: usize = 2048;

/// The answer to a request asked before, and the engine that gave it.
#[derive(Default)]
struct Kept {
    engine: usize,
    url: String,
    source: String,
    kind: String,
    blocks: bool,
}

thread_local! {
    static ANSWERS: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
}

/// The slot of a request: `FxHash`'s multiply and rotate over 8 bytes at a time, which spreads
/// requests well enough, as an answer is used only once its request is compared in full.
fn slot(parts: [&[u8]; 3], engine: usize) -> usize {
    let step =
        |hash: u64, word: u64| (hash.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    let mut hash = step(0, u64::try_from(engine).unwrap_or_default());
    for part in parts {
        let (words, rest) = part.as_chunks::<8>();
        for word in words {
            hash = step(hash, u64::from_le_bytes(*word));
        }
        let mut last = [0xff; 8];
        last.iter_mut().zip(rest).for_each(|(to, from)| *to = *from);
        hash = step(hash, u64::from_le_bytes(last));
    }
    usize::try_from(hash >> 54).unwrap_or_default() % KEPT
}

/// [`blocks`], answering a request asked before from the thread's kept answers: a site's
/// scripts, styles, fonts and tags come back on every page of it. Only for engines from
/// [`stophium_block_open`], which live for the rest of the process, so an engine's address
/// names it for good.
fn kept_answer(engine: &'static Engine, url: &str, source: &str, kind: &str) -> bool {
    if url.len() + source.len() > LONGEST_KEPT {
        return blocks(engine, url, source, kind);
    }
    let address = std::ptr::from_ref(engine).addr();
    let slot = slot([url, source, kind].map(str::as_bytes), address);
    let asked = |kept: &&Kept| {
        (kept.engine, kept.url.as_str(), kept.source.as_str()) == (address, url, source)
            && kept.kind == kind
    };
    let known = ANSWERS.with_borrow(|answers| answers.get(slot).filter(asked).map(|k| k.blocks));
    if let Some(blocks) = known {
        return blocks;
    }
    let answer = blocks(engine, url, source, kind);
    ANSWERS.with_borrow_mut(|answers| {
        if answers.is_empty() {
            answers.resize_with(KEPT, Kept::default);
        }
        if let Some(kept) = answers.get_mut(slot) {
            kept.engine = address;
            kept.url.replace_range(.., url);
            kept.source.replace_range(.., source);
            kept.kind.replace_range(.., kind);
            kept.blocks = answer;
        }
    });
    answer
}

#[cfg(test)]
mod tests;
