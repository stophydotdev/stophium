//! Record files: one JSON file per session or browser context, named for it.

use std::fs;
use std::io;
use std::path::Path;

use super::Record;
use crate::failure::{Code, Failure, Result};

/// `name.json`, for a `what` name that cannot reach outside its folder.
pub(crate) fn file_name(name: &str, what: &str) -> Result<String> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if valid {
        Ok(format!("{name}.json"))
    } else {
        Err(Failure::new(
            Code::Usage,
            format!("{what} name `{name}`: use 1 to 64 letters, digits, `-` or `_`"),
        ))
    }
}

/// The record at `path`, or `None` when there is none.
pub(crate) fn read(path: &Path) -> Result<Option<Record>> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| io_failure(path, error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_failure(path, error)),
    }
}

/// Writes the record through a temporary file, so a reader never sees half of it.
pub(crate) fn write(path: &Path, record: &Record) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| io_failure(dir, error))?;
    }
    let text = serde_json::to_string(record).map_err(|error| io_failure(path, error))?;
    let partial = path.with_extension(format!("json.{}.partial", std::process::id()));
    fs::write(&partial, text).map_err(|error| io_failure(&partial, error))?;
    fs::rename(&partial, path).map_err(|error| io_failure(path, error))
}

pub(crate) fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(io_failure(path, error)),
        _ => Ok(()),
    }
}

/// The names of the records in `dir`, sorted.
pub(crate) fn names(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_failure(dir, error)),
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.strip_suffix(".json").map(str::to_owned)
        })
        .collect();
    names.sort();
    Ok(names)
}

fn io_failure(path: &Path, error: impl std::fmt::Display) -> Failure {
    Failure::new(Code::Io, format!("{}: {error}", path.display()))
}
