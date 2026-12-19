//! Who the browser claims to be: the switches and environment every launch shares, and the
//! real device it looks like, from records captured with `chromium/devices/capture.html` and
//! kept in `STOPHIUM_HOME/devices`.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The binary and the identity it presents, shared by `serve` and `args`.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "cli", derive(clap::Args))]
pub(crate) struct Identity {
    /// The stophium Chromium binary itself, not a launcher script that forks it. Defaults to
    /// the build `stophium install` downloads.
    #[cfg_attr(feature = "cli", arg(long, env = "STOPHIUM_CHROME"))]
    pub(crate) chrome: Option<PathBuf>,
    /// The OS to look like, taken from a real device captured on it. The host's own OS
    /// shows when left out.
    #[cfg_attr(feature = "cli", arg(long, value_enum))]
    pub(crate) os: Option<Os>,
    /// The browser to look like. It always reports the Chromium version stophium ships.
    #[cfg_attr(feature = "cli", arg(long, value_enum, default_value_t))]
    pub(crate) browser: Browser,
    /// One captured device record to look like, made with chromium/devices/capture.html.
    /// Overrides `--os`.
    #[cfg_attr(feature = "cli", arg(long))]
    pub(crate) device: Option<PathBuf>,
    /// Seed for canvas, audio and WebGL readback noise. Random when left out.
    #[cfg_attr(feature = "cli", arg(long))]
    pub(crate) seed: Option<u64>,
    /// IANA time zone the browser reports, such as `America/New_York`. Match it to the proxy's exit.
    #[cfg_attr(feature = "cli", arg(long))]
    pub(crate) timezone: Option<String>,
    /// Public IP that WebRTC reports. Match it to the proxy's exit.
    #[cfg_attr(feature = "cli", arg(long))]
    pub(crate) webrtc_ip: Option<String>,
    /// Language and region the browser reports, such as `de-DE`: `navigator.language`, Intl
    /// formats and Accept-Language. Match it to the proxy's exit.
    #[cfg_attr(feature = "cli", arg(long))]
    pub(crate) locale: Option<String>,
    /// Extra Chromium switches, after `--`.
    #[cfg_attr(feature = "cli", arg(last = true))]
    pub(crate) extra: Vec<String>,
}

/// An OS a device was captured on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum Os {
    /// Windows.
    Windows,
    /// macOS.
    Macos,
    /// Linux.
    Linux,
}

/// A browser to look like. Each reports the Chromium version stophium ships, as the real
/// browser of that version does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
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

impl Identity {
    /// The browser to start: `--chrome`, `STOPHIUM_CHROME`, or the installed build.
    pub(crate) fn chrome(&self) -> Result<PathBuf, String> {
        crate::browser::install::chrome(self.chrome.as_deref())
    }

    /// The device record this identity presents: `--device`, else one captured on `--os`,
    /// else none. Fails for an OS with no capture, and for a browser whose brand and features
    /// this build cannot present yet, rather than claim it while looking like Chrome.
    pub(crate) fn device(&self) -> Result<Option<PathBuf>, String> {
        if self.browser != Browser::Chrome {
            return Err(format!(
                "--browser {} needs a stophium Chromium build that presents it, which has not \
                 shipped yet; use --browser chrome",
                browser_name(self.browser)
            ));
        }
        match (&self.device, self.os) {
            (Some(device), _) => Ok(Some(device.clone())),
            (None, Some(os)) => {
                let home = crate::home::cache().map_err(|failure| failure.to_string())?;
                let seed = self.seed.unwrap_or_else(random_seed);
                let dir = home.join("devices");
                crate::browser::devices::unpack(&dir)?;
                pick(&dir, os, seed).map(Some)
            }
            (None, None) => Ok(None),
        }
    }

    /// The stophium switches for this identity presenting `device`, with a random seed when
    /// none was given.
    pub(crate) fn switches(&self, device: Option<&Path>) -> Vec<String> {
        let seed = self.seed.unwrap_or_else(random_seed);
        let switches = [
            Some(format!("--stophium-seed={seed}")),
            device.map(|device| format!("--stophium-persona={}", device.display())),
            (self.webrtc_ip.as_ref()).map(|ip| format!("--stophium-webrtc-ip={ip}")),
            (self.locale.as_ref()).map(|locale| format!("--lang={locale}")),
        ];
        let switches = switches.into_iter().flatten();
        switches.chain(self.extra.iter().cloned()).collect()
    }

    /// Environment variables Chromium needs. The time zone is read from `TZ` at startup,
    /// so every Intl and Date API in pages and workers agrees with it. On Linux Chromium
    /// ignores `--lang` and takes its locale from `LANGUAGE`, then derives Accept-Language
    /// from it as a localized install would.
    pub(crate) fn env(&self) -> Vec<(&'static str, String)> {
        let variables = [("TZ", &self.timezone), ("LANGUAGE", &self.locale)];
        let set = variables
            .into_iter()
            .map(|(name, value)| Some((name, value.clone()?)));
        set.flatten().collect()
    }
}

pub(crate) fn random_seed() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.finish()
}

/// One device captured on `os`, chosen by `seed` from the records in `dir`.
fn pick(dir: &Path, os: Os, seed: u64) -> Result<PathBuf, String> {
    let os = os_name(os);
    let captured_on = |path: &PathBuf| {
        let record: Option<Value> = fs::read(path)
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok());
        let captured = record
            .as_ref()
            .and_then(|record| record.pointer("/platform/os"));
        captured.and_then(Value::as_str) == Some(os)
    };
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut captured: Vec<PathBuf> = entries
        .map(|entry| entry.path())
        .filter(captured_on)
        .collect();
    captured.sort();
    let count = u64::try_from(captured.len()).unwrap_or(u64::MAX);
    let index = seed
        .checked_rem(count)
        .and_then(|index| usize::try_from(index).ok());
    let device = index.and_then(|index| captured.into_iter().nth(index));
    device.ok_or_else(|| {
        format!(
            "no device captured on {os} in {}: capture one with chromium/devices/capture.html \
             and save it there, or pass --device <file>",
            dir.display()
        )
    })
}

/// The OS as `--os` and device records name it.
fn os_name(os: Os) -> &'static str {
    match os {
        Os::Windows => "windows",
        Os::Macos => "macos",
        Os::Linux => "linux",
    }
}

/// The browser as `--browser` names it.
fn browser_name(browser: Browser) -> &'static str {
    match browser {
        Browser::Chrome => "chrome",
        Browser::Edge => "edge",
        Browser::Brave => "brave",
        Browser::Helium => "helium",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{Browser, Identity, Os, pick};

    #[test]
    fn identity_becomes_stophium_switches_and_tz_and_the_seed_is_random_when_left_out() {
        let identity = Identity {
            seed: Some(7),
            webrtc_ip: Some("203.0.113.7".to_owned()),
            timezone: Some("America/New_York".to_owned()),
            locale: Some("de-DE".to_owned()),
            extra: vec!["--disable-gpu".to_owned()],
            ..Identity::default()
        };
        assert_eq!(
            identity.switches(Some(Path::new("/p/windows.json"))),
            [
                "--stophium-seed=7",
                "--stophium-persona=/p/windows.json",
                "--stophium-webrtc-ip=203.0.113.7",
                "--lang=de-DE",
                "--disable-gpu",
            ]
        );
        let (zone, locale) = ("America/New_York".to_owned(), "de-DE".to_owned());
        assert_eq!(identity.env(), [("TZ", zone), ("LANGUAGE", locale)]);
        let switches = Identity::default().switches(None);
        assert!(matches!(&switches[..], [seed] if seed.starts_with("--stophium-seed=")));
    }

    #[test]
    fn a_device_is_picked_by_the_os_it_was_captured_on_and_only_chrome_ships_today() {
        let dir = std::env::temp_dir().join(format!("stophium-devices-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let platform = |os: &str| format!(r#"{{"id":"x","platform":{{"os":"{os}"}}}}"#);
        for (file, os) in [
            ("a-windows", "windows"),
            ("b-windows", "windows"),
            ("c-macos", "macos"),
        ] {
            fs::write(dir.join(file).with_extension("json"), platform(os)).unwrap();
        }
        fs::write(dir.join("notes.txt"), "not a device").unwrap();
        for (os, seed, file) in [
            (Os::Windows, 0, "a-windows.json"),
            (Os::Windows, 3, "b-windows.json"),
            (Os::Macos, 7, "c-macos.json"),
        ] {
            assert_eq!(pick(&dir, os, seed).unwrap(), dir.join(file));
        }
        let missing = pick(&dir, Os::Linux, 0).unwrap_err();
        assert!(missing.contains("no device captured on linux"), "{missing}");
        fs::remove_dir_all(dir).unwrap();
        let edge = Identity {
            browser: Browser::Edge,
            ..Identity::default()
        };
        let refused = edge.device().unwrap_err();
        assert!(refused.starts_with("--browser edge needs"), "{refused}");
        assert_eq!(Identity::default().device(), Ok(None));
    }
}
