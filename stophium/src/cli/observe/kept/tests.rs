use std::fs::{self, DirBuilder};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use super::{prune, save};
use crate::cli::snapshot::diff::{Kept, Mode};

fn scratch() -> PathBuf {
    let seed = crate::browser::identity::random_seed();
    std::env::temp_dir().join(format!("stophium-kept-{seed:016x}"))
}

fn kept() -> Kept {
    let mode = serde_json::to_value(Mode::whole(false, 100)).unwrap();
    serde_json::from_value(json!({"document": "d", "mode": mode, "lines": []})).unwrap()
}

fn bits(at: &Path) -> u32 {
    fs::metadata(at).unwrap().permissions().mode() & 0o777
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_kept_snapshot_is_private_and_only_the_newest_tabs_stay() {
    let snapshots = scratch().join("snapshots");
    let path = snapshots.join("tab-a.json");
    save(&path, &kept()).unwrap();
    assert_eq!(bits(&snapshots), 0o700);
    assert_eq!(bits(&path), 0o600);

    for tab in 0..5 {
        std::thread::sleep(Duration::from_millis(20));
        fs::write(snapshots.join(format!("tab-{tab}.json")), b"{}").unwrap();
    }
    prune(&snapshots, 3);
    assert_eq!(
        names(&snapshots),
        ["tab-2.json", "tab-3.json", "tab-4.json"]
    );
    fs::remove_dir_all(snapshots.parent().unwrap()).unwrap();
}

#[test]
fn a_loose_snapshots_folder_is_tightened() {
    let snapshots = scratch().join("snapshots");
    DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(&snapshots)
        .unwrap();
    fs::set_permissions(&snapshots, fs::Permissions::from_mode(0o755)).unwrap();
    save(&snapshots.join("tab-a.json"), &kept()).unwrap();
    assert_eq!(bits(&snapshots), 0o700);
    fs::remove_dir_all(snapshots.parent().unwrap()).unwrap();
}

#[test]
fn prune_leaves_partials_and_other_files() {
    let snapshots = scratch().join("snapshots");
    fs::create_dir_all(&snapshots).unwrap();
    fs::write(snapshots.join("tab-a.json.0123456789abcdef.partial"), b"{").unwrap();
    fs::write(snapshots.join("notes.txt"), b"").unwrap();
    for tab in 0..3 {
        std::thread::sleep(Duration::from_millis(20));
        fs::write(snapshots.join(format!("tab-{tab}.json")), b"{}").unwrap();
    }
    prune(&snapshots, 1);
    assert_eq!(
        names(&snapshots),
        [
            "notes.txt",
            "tab-2.json",
            "tab-a.json.0123456789abcdef.partial"
        ]
    );
    fs::remove_dir_all(snapshots.parent().unwrap()).unwrap();
}

#[test]
fn concurrent_saves_all_land() {
    let snapshots = scratch().join("snapshots");
    let writers: Vec<_> = (0..8)
        .map(|writer| {
            let path = snapshots.join(format!("tab-{}.json", writer % 3));
            std::thread::spawn(move || (0..50).try_for_each(|_| save(&path, &kept())))
        })
        .collect();
    for writer in writers {
        writer.join().unwrap().unwrap();
    }
    assert_eq!(
        names(&snapshots),
        ["tab-0.json", "tab-1.json", "tab-2.json"]
    );
    fs::remove_dir_all(snapshots.parent().unwrap()).unwrap();
}

#[test]
fn planted_symlinks_are_not_followed() {
    let root = scratch();
    let snapshots = root.join("snapshots");
    let target = root.join("target");
    fs::create_dir_all(&snapshots).unwrap();
    fs::write(&target, b"untouched").unwrap();
    let path = snapshots.join("tab-a.json");
    let predictable = format!("tab-a.json.{}.partial", std::process::id());
    symlink(&target, snapshots.join(predictable)).unwrap();
    save(&path, &kept()).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"untouched");

    let elsewhere = root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let linked = root.join("linked");
    symlink(&elsewhere, &linked).unwrap();
    assert!(save(&linked.join("tab-a.json"), &kept()).is_err());
    assert_eq!(names(&elsewhere), Vec::<String>::new());
    fs::remove_dir_all(&root).unwrap();
}
