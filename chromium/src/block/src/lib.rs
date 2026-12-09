//! Brave's adblock engine behind a C ABI. The browser process loads this library, opens the
//! engine file that `stophium --block` compiled with the same `adblock` version, and asks it
//! about each request. Built from the CLI's workspace, so both always share one version.

use std::ffi::{CStr, c_char};
use std::fs;
use std::path::Path;

use adblock::Engine;
use adblock::request::Request;

/// Reads the engine file at `path`. `None` when the file is missing or another `adblock`
/// version wrote it.
#[must_use]
pub fn open(path: &Path) -> Option<Engine> {
    let bytes = fs::read(path).ok()?;
    let mut engine = Engine::default();
    engine.deserialize(&bytes).ok()?;
    Some(engine)
}

/// Whether the engine blocks a request for `url` made by a page at `source`. `kind` is the
/// request type in filter-list terms: `document`, `subdocument`, `script`, `image`, ...
#[must_use]
pub fn blocks(engine: &Engine, url: &str, source: &str, kind: &str) -> bool {
    Request::new(url, source, kind, "GET")
        .is_ok_and(|request| engine.check_network_request(&request).should_block())
}

/// Opens the engine file at `path` for the rest of the process. Null when it cannot be read.
///
/// # Safety
///
/// `path` is a NUL-terminated string that stays valid during the call.
#[expect(unsafe_code, reason = "the browser calls in through the C ABI")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stophium_block_open(path: *const c_char) -> *const Engine {
    let path = unsafe { CStr::from_ptr(path) };
    path.to_str()
        .ok()
        .and_then(|path| open(Path::new(path)))
        .map_or(std::ptr::null(), |engine| Box::leak(Box::new(engine)))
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
    let (engine, url, source, kind) = unsafe {
        (
            &*engine,
            CStr::from_ptr(url),
            CStr::from_ptr(source),
            CStr::from_ptr(kind),
        )
    };
    match (url.to_str(), source.to_str(), kind.to_str()) {
        (Ok(url), Ok(source), Ok(kind)) => blocks(engine, url, source, kind),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use adblock::Engine;
    use adblock::lists::{FilterSet, ParseOptions};

    use super::{blocks, open};

    fn file(name: &str, bytes: &[u8]) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("stophium-block-{}-{name}", std::process::id()));
        fs::write(&path, bytes).expect("write the file");
        path
    }

    #[test]
    fn an_engine_file_blocks_by_rule_and_by_resource_type() {
        let mut set = FilterSet::new(false);
        set.add_filter_list(
            "||ads.example^\n*$image,third-party".to_owned(),
            ParseOptions::default(),
        );
        let path = file("engine", &Engine::new_with_filter_set(set).serialize());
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
        fs::remove_file(path).ok();
    }

    #[test]
    fn a_file_that_is_not_an_engine_does_not_open() {
        let path = file("garbage", b"not an engine");
        assert!(open(&path).is_none());
        fs::remove_file(&path).ok();
        assert!(open(&path).is_none());
    }
}
