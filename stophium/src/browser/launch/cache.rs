//! `--cache shared`: one HTTP disk cache for every session, so scripts, styles and images
//! a page shares with earlier jobs come from disk instead of the network. Chromium's disk
//! cache keeps its index in memory and writes it back at exit, so two browsers on one cache
//! never see each other's entries and overwrite each other's index. One browser at a time
//! holds the shared cache; the others keep their own.

use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use rustix::fs::{FlockOperation, flock};

use crate::cli::commands::Output;
use crate::poll;

/// What a browser that asked for the shared cache and did not get it says.
pub(crate) const CACHE_BUSY: &str =
    "another browser holds the shared cache, so this one keeps its own";

/// Locks the cache in `dir` when no running browser holds it, else `None`. The browser gets
/// the locked file as its standard input, so the lock lasts exactly as long as the browser
/// and its helper processes run.
pub(super) fn take(dir: &Path) -> Result<Option<File>, String> {
    let failed = |path: &Path, error: std::io::Error| format!("{}: {error}", path.display());
    fs::create_dir_all(dir).map_err(|error| failed(dir, error))?;
    let path = dir.with_extension("lock");
    let mut open = OpenOptions::new();
    open.read(true).write(true).create(true).truncate(false);
    let lock = open.open(&path).map_err(|error| failed(&path, error))?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(lock)),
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
        fields.insert(
            "cache".to_owned(),
            if shared { "shared" } else { "own" }.into(),
        );
    }
}

/// Returns once no browser holds the cache in `dir`, or after five seconds. Chromium's crash
/// reporter holds it a moment after the browser exits.
pub(crate) fn wait_free(dir: &Path) {
    let free = || take(dir).map_or(Some(()), |taken| taken.map(drop));
    poll::until(Duration::from_secs(5), Duration::from_millis(10), free);
}

#[cfg(test)]
mod tests {
    use crate::browser::launch::Options;
    use crate::cli::session::Store;

    #[test]
    fn the_browser_holds_the_shared_cache_until_it_closes_and_one_holder_at_a_time() {
        let seed = crate::browser::identity::random_seed();
        let dir = std::env::temp_dir().join(format!("stophium-cache-{seed:016x}"));
        let (cache, store) = (dir.join("http-cache"), Store::at(dir.join("sessions")));
        let shared_cache = Some(cache.clone());
        let options = Options {
            shared_cache,
            ..crate::cli::testing::options()
        };
        let (first, ..) = store.open("first", &options).unwrap();
        assert_eq!(first.shared_cache.as_ref(), Some(&cache));
        assert!(
            super::take(&cache).unwrap().is_none(),
            "the browser holds the lock"
        );
        let (second, ..) = store.open("second", &options).unwrap();
        assert_eq!(
            second.shared_cache, None,
            "a second browser keeps its own cache"
        );
        store.close("first").unwrap();
        assert!(cache.join("Default/Cache").is_dir(), "chromium wrote there");
        let lock = super::take(&cache).unwrap();
        assert!(lock.is_some(), "closing frees the lock");
        assert!(
            super::take(&cache).unwrap().is_none(),
            "one holder at a time"
        );
        drop(lock);
        store.close("second").unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
