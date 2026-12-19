//! The last snapshot of each tab, kept in a file in the session's folder, which goes with the
//! session, as the CLI keeps no process between commands.

use std::fs;
use std::path::{Path, PathBuf};

use crate::cli::commands::Context;
use crate::cli::session;
use crate::cli::snapshot::diff::Kept;
use crate::failure::{Failure, Result};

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

/// Writes through a temporary file, so a command running beside never reads half of it.
pub(super) fn save(path: &Path, kept: &Kept) -> Result<()> {
    let text = serde_json::to_vec(kept).map_err(|error| Failure::io(path, error))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| Failure::io(dir, error))?;
    }
    let partial = path.with_extension(format!("json.{}.partial", std::process::id()));
    fs::write(&partial, text).map_err(|error| Failure::io(&partial, error))?;
    fs::rename(&partial, path).map_err(|error| Failure::io(path, error))
}
