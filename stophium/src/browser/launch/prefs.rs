#[cfg(test)]
mod tests;

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::{Map, Value};

/// Chromium's `DownloadRestrictions` value that blocks every download. As a profile
/// preference it holds for the browser's whole life, unlike `Browser.setDownloadBehavior`,
/// which Chromium drops when the DevTools connection that set it closes.
const BLOCK_ALL: u64 = 3;
const KEY: &str = "download_restrictions";
/// Where the profile records the restriction stophium replaced, `null` when there was none.
/// Chromium keeps keys it does not know when it writes the file back.
const MARKER: &str = "stophium";
const PREVIOUS: &str = "download_restrictions_previous";

/// Blocks every download in `profile` when `deny` holds, and otherwise restores exactly what
/// an earlier block replaced, while the profile still holds that block. A profile that already
/// blocks every download keeps its own setting, which allowing later leaves in place, and a
/// restriction the user changed since the block is theirs to keep.
///
/// Fails, changing nothing, when the preferences file is not a JSON object.
pub(super) fn restrict_downloads(profile: &Path, deny: bool) -> io::Result<()> {
    let dir = profile.join("Default");
    let path = dir.join("Preferences");
    let mut prefs = match fs::read(&path) {
        Ok(text) => serde_json::from_slice::<Map<String, Value>>(&text).map_err(|error| {
            let shown = path.display();
            let message = format!("{shown} is not a JSON object, left as it is: {error}");
            io::Error::new(ErrorKind::InvalidData, message)
        })?,
        Err(error) if error.kind() == ErrorKind::NotFound && !deny => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Map::new(),
        Err(error) => return Err(error),
    };
    let changed = if deny {
        block(&mut prefs)?
    } else {
        restore(&mut prefs)
    };
    if !changed {
        return Ok(());
    }
    fs::create_dir_all(&dir)?;
    write_atomically(&dir, &path, &serde_json::to_vec(&prefs)?)
}

fn block(prefs: &mut Map<String, Value>) -> io::Result<bool> {
    let current = prefs.get(KEY).cloned();
    if current.as_ref().and_then(Value::as_u64) == Some(BLOCK_ALL) {
        return Ok(false);
    }
    let marker = prefs
        .entry(MARKER)
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(marker) = marker.as_object_mut() else {
        let message = format!("the preferences hold a `{MARKER}` that is not an object");
        return Err(io::Error::new(ErrorKind::InvalidData, message));
    };
    marker.insert(PREVIOUS.to_owned(), current.unwrap_or(Value::Null));
    prefs.insert(KEY.to_owned(), Value::from(BLOCK_ALL));
    Ok(true)
}

fn restore(prefs: &mut Map<String, Value>) -> bool {
    let Some(marker) = prefs.get_mut(MARKER).and_then(Value::as_object_mut) else {
        return false;
    };
    let Some(previous) = marker.remove(PREVIOUS) else {
        return false;
    };
    if marker.is_empty() {
        prefs.remove(MARKER);
    }
    if prefs.get(KEY).and_then(Value::as_u64) != Some(BLOCK_ALL) {
        return true;
    }
    if previous.is_null() {
        prefs.remove(KEY);
    } else {
        prefs.insert(KEY.to_owned(), previous);
    }
    true
}

fn write_atomically(dir: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    for _ in 0..16 {
        let seed = crate::browser::identity::random_seed();
        let temp = dir.join(format!(".Preferences.{seed:016x}.stophium"));
        let opened = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp);
        let mut file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let written = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&temp, path));
        if written.is_err() {
            fs::remove_file(&temp).ok();
        }
        return written;
    }
    let message = "no free temporary name beside the preferences";
    Err(io::Error::new(ErrorKind::AlreadyExists, message))
}
