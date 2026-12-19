//! The last snapshot of each tab, kept in a file in the session's folder, which goes with the
//! session, as the CLI keeps no process between commands.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::browser::identity::random_seed;
use crate::cli::commands::Context;
use crate::cli::session;
use crate::cli::snapshot::diff::Kept;
use crate::failure::{Failure, Result};

const KEPT_TABS: usize = 32;
const PARTIAL_TRIES: usize = 16;

pub(super) fn kept_path(context: &Context, tab: &str) -> Result<PathBuf> {
    let folder = context.store.folder(&context.session)?;
    Ok(folder
        .join("snapshots")
        .join(session::file_name(tab, "tab")?))
}

/// The snapshot kept at `path`; `None` when there is none or it cannot be read, as then the
/// whole page prints.
pub(super) fn load(path: &Path) -> Option<Kept> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Writes through a temporary file, so a command running beside never reads half of it. A
/// snapshot holds the page's text, so only its owner can read it.
pub(super) fn save(path: &Path, kept: &Kept) -> Result<()> {
    let text = serde_json::to_vec(kept).map_err(|error| Failure::io(path, error))?;
    let dir = path.parent().unwrap_or(Path::new("."));
    private_dir(dir)?;
    let (partial, mut file) = create_partial(path)?;
    if let Err(error) = file.write_all(&text) {
        fs::remove_file(&partial).ok();
        return Err(Failure::io(&partial, error));
    }
    drop(file);
    if let Err(error) = fs::rename(&partial, path) {
        fs::remove_file(&partial).ok();
        return Err(Failure::io(path, error));
    }
    prune(dir, KEPT_TABS);
    Ok(())
}

fn private_dir(dir: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|error| Failure::io(dir, error))?;
    let meta = fs::symlink_metadata(dir).map_err(|error| Failure::io(dir, error))?;
    if !meta.file_type().is_dir() {
        return Err(Failure::io(dir, "is not a folder"));
    }
    if meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(Failure::io(dir, "belongs to another user"));
    }
    if meta.mode() & 0o077 != 0 {
        fs::set_permissions(dir, Permissions::from_mode(0o700))
            .map_err(|error| Failure::io(dir, error))?;
    }
    Ok(())
}

fn create_partial(path: &Path) -> Result<(PathBuf, File)> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut partial = path.to_path_buf();
    for _ in 0..PARTIAL_TRIES {
        partial = path.with_file_name(format!("{name}.{:016x}.partial", random_seed()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)
        {
            Ok(file) => return Ok((partial, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(Failure::io(&partial, error)),
        }
    }
    Err(Failure::io(&partial, ErrorKind::AlreadyExists))
}

fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut kept: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    kept.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (_, stale) in kept.into_iter().skip(keep) {
        fs::remove_file(stale).ok();
    }
}

#[cfg(test)]
mod tests;
