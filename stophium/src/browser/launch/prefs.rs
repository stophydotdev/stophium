use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use serde_json::{Map, Value};

/// Chromium's `DownloadRestrictions` value that blocks every download. As a profile
/// preference it holds for the browser's whole life, unlike `Browser.setDownloadBehavior`,
/// which Chromium drops when the DevTools connection that set it closes.
const BLOCK_ALL: u64 = 3;
const KEY: &str = "download_restrictions";

pub(super) fn restrict_downloads(profile: &Path, deny: bool) -> io::Result<()> {
    let path = profile.join("Default").join("Preferences");
    let mut prefs = match fs::read(&path) {
        Ok(text) => serde_json::from_slice::<Map<String, Value>>(&text).unwrap_or_default(),
        Err(error) if error.kind() == ErrorKind::NotFound && !deny => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Map::new(),
        Err(error) => return Err(error),
    };
    let ours = prefs.get(KEY).and_then(Value::as_u64) == Some(BLOCK_ALL);
    if deny == ours {
        return Ok(());
    }
    if deny {
        prefs.insert(KEY.to_owned(), Value::from(BLOCK_ALL));
    } else {
        prefs.remove(KEY);
    }
    fs::create_dir_all(profile.join("Default"))?;
    fs::write(&path, serde_json::to_vec(&prefs)?)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{Value, json};

    use super::restrict_downloads;

    #[test]
    fn a_denied_profile_blocks_downloads_and_an_allowed_one_drops_the_block_only() {
        let seed = crate::browser::identity::random_seed();
        let profile = std::env::temp_dir().join(format!("stophium-prefs-{seed:016x}"));
        let prefs = profile.join("Default").join("Preferences");
        let read = || serde_json::from_slice::<Value>(&fs::read(&prefs).unwrap()).unwrap();

        restrict_downloads(&profile, false).unwrap();
        assert!(
            !prefs.exists(),
            "an allowed fresh profile gets no preferences file"
        );

        fs::create_dir_all(profile.join("Default")).unwrap();
        fs::write(
            &prefs,
            json!({"intl": {"accept_languages": "de"}}).to_string(),
        )
        .unwrap();
        restrict_downloads(&profile, true).unwrap();
        assert_eq!(read()["download_restrictions"], 3);
        assert_eq!(read()["intl"]["accept_languages"], "de");

        restrict_downloads(&profile, false).unwrap();
        assert_eq!(read(), json!({"intl": {"accept_languages": "de"}}));
        fs::remove_dir_all(profile).unwrap();
    }
}
