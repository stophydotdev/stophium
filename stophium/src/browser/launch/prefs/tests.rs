use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::restrict_downloads;

struct Profile {
    dir: PathBuf,
    prefs: PathBuf,
}

impl Profile {
    fn new() -> Self {
        let seed = crate::browser::identity::random_seed();
        let dir = std::env::temp_dir().join(format!("stophium-prefs-{seed:016x}"));
        let prefs = dir.join("Default").join("Preferences");
        Self { dir, prefs }
    }

    fn write(&self, bytes: &[u8]) {
        fs::create_dir_all(self.dir.join("Default")).unwrap();
        fs::write(&self.prefs, bytes).unwrap();
    }

    fn read(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.prefs).unwrap()).unwrap()
    }

    fn files(&self) -> Vec<String> {
        let entries = fs::read_dir(self.dir.join("Default")).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.collect()
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).ok();
    }
}

#[test]
fn a_denied_profile_blocks_downloads_and_an_allowed_one_drops_the_block_only() {
    let profile = Profile::new();
    restrict_downloads(&profile.dir, false).unwrap();
    assert!(
        !profile.prefs.exists(),
        "an allowed fresh profile gets no file"
    );

    let mine = json!({"intl": {"accept_languages": "de"}});
    profile.write(mine.to_string().as_bytes());
    restrict_downloads(&profile.dir, true).unwrap();
    assert_eq!(profile.read()["download_restrictions"], 3);
    assert_eq!(profile.read()["intl"]["accept_languages"], "de");
    let mode = fs::metadata(&profile.prefs).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        profile.files(),
        ["Preferences"],
        "no temporary file is left"
    );

    restrict_downloads(&profile.dir, false).unwrap();
    assert_eq!(profile.read(), mine);
}

#[test]
fn corrupt_preferences_are_refused_and_left_as_they_are() {
    let profile = Profile::new();
    let corrupt = b"{\"intl\": {\"accept_languages\": \"de\"";
    profile.write(corrupt);
    for deny in [true, false] {
        let error = restrict_downloads(&profile.dir, deny).unwrap_err();
        assert!(error.to_string().contains("not a JSON object"), "{error}");
        assert_eq!(fs::read(&profile.prefs).unwrap(), corrupt);
    }
}

#[test]
fn a_restriction_the_user_set_is_kept_and_restored_exactly() {
    let profile = Profile::new();
    profile.write(
        json!({"download_restrictions": 1, "a": 2})
            .to_string()
            .as_bytes(),
    );
    restrict_downloads(&profile.dir, true).unwrap();
    assert_eq!(profile.read()["download_restrictions"], 3);
    restrict_downloads(&profile.dir, true).unwrap();
    restrict_downloads(&profile.dir, false).unwrap();
    assert_eq!(profile.read(), json!({"download_restrictions": 1, "a": 2}));

    let blocked = json!({"download_restrictions": 3});
    profile.write(blocked.to_string().as_bytes());
    restrict_downloads(&profile.dir, true).unwrap();
    restrict_downloads(&profile.dir, false).unwrap();
    assert_eq!(profile.read(), blocked, "the user's own block stays");
}

#[test]
fn a_restriction_the_user_changes_between_launches_survives() {
    let profile = Profile::new();
    restrict_downloads(&profile.dir, true).unwrap();
    let mut changed = profile.read();
    changed["download_restrictions"] = json!(1);
    profile.write(changed.to_string().as_bytes());
    restrict_downloads(&profile.dir, false).unwrap();
    assert_eq!(profile.read(), json!({"download_restrictions": 1}));

    restrict_downloads(&profile.dir, true).unwrap();
    let mut changed_again = profile.read();
    changed_again["download_restrictions"] = json!(2);
    profile.write(changed_again.to_string().as_bytes());
    restrict_downloads(&profile.dir, true).unwrap();
    restrict_downloads(&profile.dir, false).unwrap();
    assert_eq!(profile.read(), json!({"download_restrictions": 2}));
}

#[test]
fn only_the_marker_decides_what_allowing_removes() {
    let profile = Profile::new();
    restrict_downloads(&profile.dir, true).unwrap();
    let marker = json!({"download_restrictions_previous": null});
    assert_eq!(profile.read()["stophium"], marker);
    let mut chromium_wrote = profile.read();
    chromium_wrote["profile"] = json!({"name": "Person 1"});
    profile.write(chromium_wrote.to_string().as_bytes());
    restrict_downloads(&profile.dir, false).unwrap();
    assert_eq!(profile.read(), json!({"profile": {"name": "Person 1"}}));
}
