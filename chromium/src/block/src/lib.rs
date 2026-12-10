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
        (Ok(url), Ok(source), Ok(kind)) => blocks(unsafe { &*engine }, url, source, kind),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use adblock::Engine;
    use adblock::lists::{FilterSet, ParseOptions};
    use adblock::request::Request;

    use super::{blocks, open, request};

    #[test]
    fn a_request_reads_as_request_new_reads_it_whatever_source_came_before() {
        let read = |request: &Request| {
            let Request {
                request_type,
                is_http,
                is_https,
                is_supported,
                is_third_party,
                url,
                hostname,
                hostname_hashes,
                source_hostname_hashes,
                ..
            } = request;
            format!(
                "{request_type:?} {is_http} {is_https} {is_supported} {is_third_party} {url} \
                 {hostname} {hostname_hashes:?} {source_hostname_hashes:?} {:?}",
                request.get_tokens()
            )
        };
        let urls = [
            "https://Ads.Example.com:8443/A.js?x=1#f",
            "http://127.0.0.1:8080/pixel.gif",
            "https://[::1]/x",
            "wss://socket.example/feed",
            "https://bücher.example/b",
            "https://cdn.news.co.uk/app.js",
            "blob:https://x.example/0b1c",
            "data:text/plain,hi",
            "//no-scheme.example/x",
            "no-scheme.example:8080/x",
        ];
        let sources = [
            "https://news.example/",
            "https://sub.news.co.uk/",
            "https://news.example/",
            "",
            "null",
            "file:///tmp/page.html",
            "https://cdn.news.co.uk/",
        ];
        let asks = sources
            .iter()
            .flat_map(|source| urls.map(|url| (url, *source)));
        for (url, source) in asks {
            let expected = Request::new(url, source, "script", "GET").ok();
            let built = request(url, source, "script");
            let (built, expected) = (built.as_ref().map(read), expected.as_ref().map(read));
            assert_eq!(built, expected, "{url} from {source}");
        }
    }

    #[test]
    fn an_engine_file_blocks_by_rule_and_by_resource_type_and_nothing_else_opens() {
        let path = std::env::temp_dir().join(format!("stophium-block-{}", std::process::id()));
        let mut set = FilterSet::new(false);
        let rules = "||ads.example^\n*$image,third-party".to_owned();
        set.add_filter_list(rules, ParseOptions::default());
        fs::write(&path, Engine::new_with_filter_set(set).serialize()).expect("write the engine");
        let engine = open(&path).expect("the engine opens");
        let page = "https://news.example/story";
        assert!(blocks(&engine, "https://ads.example/a.js", page, "script"));
        assert!(blocks(&engine, "https://cdn.other/cat.png", page, "image"));
        assert!(!blocks(&engine, "https://cdn.other/app.js", page, "script"));
        assert!(!blocks(
            &engine,
            "https://news.example/logo.png",
            page,
            "image"
        ));

        fs::write(&path, b"not an engine").expect("write the file");
        assert!(open(&path).is_none());
        fs::remove_file(&path).ok();
        assert!(open(&path).is_none());
    }
}
