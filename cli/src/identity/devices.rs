//! Real devices to look like: records captured with `chromium/devices/capture.html`, kept in
//! `STOPHIUM_HOME/devices`, and picked by the OS they were captured on.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// An OS a device was captured on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Os {
    Windows,
    Macos,
    Linux,
}

/// A browser to look like. Each reports the Chromium version stophium ships, as the real
/// browser of that version does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub(crate) enum Browser {
    #[default]
    Chrome,
    /// Microsoft Edge. Not in this build yet.
    Edge,
    /// Brave. Not in this build yet.
    Brave,
    /// Helium. Not in this build yet. Few people use it, so it stands out more than Chrome.
    Helium,
}

impl Browser {
    /// Fails for a browser whose brand and features this build cannot present yet, rather
    /// than claim it while looking like Chrome.
    pub(crate) fn supported(self) -> Result<(), String> {
        match self {
            Self::Chrome => Ok(()),
            Self::Edge | Self::Brave | Self::Helium => Err(format!(
                "--browser {} needs a stophium Chromium build that presents it, which has not \
                 shipped yet; use --browser chrome",
                name(&self)
            )),
        }
    }
}

/// The fields of a device record this reads. Chromium validates the rest.
#[derive(Deserialize)]
struct Record {
    platform: Option<Platform>,
}

#[derive(Deserialize)]
struct Platform {
    os: Os,
}

/// One device captured on `os`, chosen by `seed` from the records in `STOPHIUM_HOME/devices`.
pub(super) fn pick(os: Os, seed: u64) -> Result<PathBuf, String> {
    let dir = crate::session::home()
        .map_err(|failure| failure.to_string())?
        .join("devices");
    pick_in(&dir, os, seed)
}

fn pick_in(dir: &Path, os: Os, seed: u64) -> Result<PathBuf, String> {
    let mut captured: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| captured_on(path) == Some(os))
        .collect();
    captured.sort();
    let count = u64::try_from(captured.len()).unwrap_or(u64::MAX);
    let index = seed
        .checked_rem(count)
        .and_then(|index| usize::try_from(index).ok());
    index
        .and_then(|index| captured.into_iter().nth(index))
        .ok_or_else(|| {
            format!(
                "no device captured on {} in {}: capture one with chromium/devices/capture.html \
                 and save it there, or pass --device <file>",
                name(&os),
                dir.display()
            )
        })
}

fn name(value: &impl clap::ValueEnum) -> String {
    value
        .to_possible_value()
        .map_or_else(String::new, |value| value.get_name().to_owned())
}

fn captured_on(path: &Path) -> Option<Os> {
    let text = fs::read_to_string(path).ok()?;
    Some(serde_json::from_str::<Record>(&text).ok()?.platform?.os)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Browser, Os, pick_in};

    #[test]
    fn a_device_is_picked_by_the_os_it_was_captured_on() {
        let dir = std::env::temp_dir().join(format!("stophium-devices-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let platform = |os: &str| format!(r#"{{"id":"x","platform":{{"os":"{os}"}}}}"#);
        fs::write(dir.join("a-windows.json"), platform("windows")).unwrap();
        fs::write(dir.join("b-windows.json"), platform("windows")).unwrap();
        fs::write(dir.join("c-macos.json"), platform("macos")).unwrap();
        fs::write(dir.join("notes.txt"), "not a device").unwrap();
        assert_eq!(
            pick_in(&dir, Os::Windows, 0).unwrap(),
            dir.join("a-windows.json")
        );
        assert_eq!(
            pick_in(&dir, Os::Windows, 3).unwrap(),
            dir.join("b-windows.json")
        );
        assert_eq!(
            pick_in(&dir, Os::Macos, 7).unwrap(),
            dir.join("c-macos.json")
        );
        let missing = pick_in(&dir, Os::Linux, 0).unwrap_err();
        assert!(missing.contains("no device captured on linux"), "{missing}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_chrome_ships_today() {
        assert_eq!(Browser::Chrome.supported(), Ok(()));
        let edge = Browser::Edge.supported().unwrap_err();
        assert!(edge.starts_with("--browser edge needs"), "{edge}");
    }
}
