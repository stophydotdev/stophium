//! The last snapshot of each tab, kept in a file in the session's folder, which goes with the
//! session, as the CLI keeps no process between commands.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::cli::commands::Context;
use crate::cli::session;
use crate::cli::snapshot::diff::Kept;
use crate::failure::{Failure, Result};

const KEPT_TABS: usize = 32;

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
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|error| Failure::io(dir, error))?;
    let partial = path.with_extension(format!("json.{}.partial", std::process::id()));
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)
        .and_then(|mut file| file.write_all(&text))
        .map_err(|error| Failure::io(&partial, error))?;
    fs::rename(&partial, path).map_err(|error| Failure::io(path, error))?;
    prune(dir, KEPT_TABS);
    Ok(())
}

fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut kept: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    kept.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (_, stale) in kept.into_iter().skip(keep) {
        fs::remove_file(stale).ok();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::Duration;

    use serde_json::json;

    use super::{prune, save};
    use crate::cli::snapshot::diff::{Kept, Mode};

    #[test]
    fn a_kept_snapshot_is_private_and_only_the_newest_tabs_stay() {
        let seed = crate::browser::identity::random_seed();
        let snapshots = std::env::temp_dir()
            .join(format!("stophium-kept-{seed:016x}"))
            .join("snapshots");
        let mode = serde_json::to_value(Mode::whole(false, 100)).unwrap();
        let kept: Kept =
            serde_json::from_value(json!({"document": "d", "mode": mode, "lines": []})).unwrap();
        let path = snapshots.join("tab-a.json");
        save(&path, &kept).unwrap();
        let bits = |at: &Path| fs::metadata(at).unwrap().permissions().mode() & 0o777;
        assert_eq!(bits(&snapshots), 0o700);
        assert_eq!(bits(&path), 0o600);

        for tab in 0..5 {
            std::thread::sleep(Duration::from_millis(20));
            fs::write(snapshots.join(format!("tab-{tab}.json")), b"{}").unwrap();
        }
        prune(&snapshots, 3);
        let mut left: Vec<String> = fs::read_dir(&snapshots)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["tab-2.json", "tab-3.json", "tab-4.json"]);
        fs::remove_dir_all(snapshots.parent().unwrap()).unwrap();
    }
}
