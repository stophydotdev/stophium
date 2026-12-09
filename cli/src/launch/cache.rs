//! `--cache shared`: one HTTP disk cache for every session, so scripts, styles and images
//! a page shares with earlier jobs come from disk instead of the network. Chromium's disk
//! cache keeps its index in memory and writes it back at exit, so two browsers on one cache
//! never see each other's entries and overwrite each other's index. One browser at a time
//! holds the shared cache; the others keep their own.

use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{FlockOperation, flock};

use crate::commands::Output;

/// What a browser that asked for the shared cache and did not get it says.
pub(crate) const CACHE_BUSY: &str =
    "another browser holds the shared cache, so this one keeps its own";

/// The shared cache, taken for one browser.
pub(super) struct Taken {
    /// The folder Chromium keeps the cache in.
    pub(super) dir: PathBuf,
    /// The locked file. The browser gets it as its standard input, so the lock lasts exactly
    /// as long as the browser and its helper processes run.
    pub(super) lock: File,
}

/// Takes the cache in `dir` when no running browser holds it, else `None`.
pub(super) fn take(dir: &Path) -> Result<Option<Taken>, String> {
    let failed = |path: &Path, error: std::io::Error| format!("{}: {error}", path.display());
    fs::create_dir_all(dir).map_err(|error| failed(dir, error))?;
    let path = dir.with_extension("lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| failed(&path, error))?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(Taken {
            dir: dir.to_path_buf(),
            lock,
        })),
        Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(failed(&path, error.into())),
    }
}

/// Says which cache a browser started with `--cache shared` got.
pub(crate) fn mention_cache(output: &mut Output, shared: bool) {
    if !shared {
        output.text.push('\n');
        output.text.push_str(CACHE_BUSY);
    }
    if let Some(fields) = output.json.as_object_mut() {
        let cache = if shared { "shared" } else { "own" };
        fields.insert("cache".to_owned(), cache.into());
    }
}

/// Returns once no browser holds the cache in `dir`, or after five seconds. Chromium's crash
/// reporter holds it a moment after the browser exits.
pub(crate) fn wait_free(dir: &Path) {
    let started = Instant::now();
    while take(dir).is_ok_and(|taken| taken.is_none()) && started.elapsed() < Duration::from_secs(5)
    {
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::{take, wait_free};
    use crate::launch::Options;
    use crate::session::Store;

    fn temp() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "stophium-cache-{:016x}",
            crate::identity::random_seed()
        ))
    }

    #[test]
    fn the_browser_holds_the_shared_cache_until_it_closes() {
        let dir = temp();
        let cache = dir.join("http-cache");
        let store = Store::at(dir.join("sessions"));
        let options = Options {
            shared_cache: Some(cache.clone()),
            ..crate::testing::options()
        };
        let (first, ..) = store.open("first", &options).unwrap();
        assert_eq!(first.shared_cache.as_ref(), Some(&cache));
        assert!(
            take(&cache).unwrap().is_none(),
            "the browser holds the lock"
        );
        let (second, ..) = store.open("second", &options).unwrap();
        assert_eq!(
            second.shared_cache, None,
            "a second browser keeps its own cache"
        );
        store.close("first").unwrap();
        assert!(cache.join("Default/Cache").is_dir(), "chromium wrote there");
        assert!(take(&cache).unwrap().is_some(), "closing frees the lock");
        store.close("second").unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_holder_at_a_time() {
        let dir = temp();
        let first = take(&dir).unwrap().unwrap();
        assert!(take(&dir).unwrap().is_none());
        drop(first);
        wait_free(&dir);
        assert!(take(&dir).unwrap().is_some());
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_file(dir.with_extension("lock")).unwrap();
    }
}
