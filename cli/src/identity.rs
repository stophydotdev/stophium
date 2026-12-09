//! Who the browser claims to be: the switches and environment every launch shares.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;

/// The binary and the identity it presents, shared by `serve` and `args`.
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct Identity {
    /// The stophium Chromium binary itself, not a launcher script that forks it.
    #[arg(long, env = "STOPHIUM_CHROME")]
    pub(crate) chrome: PathBuf,
    /// A persona record captured with chromium/personas/capture.html.
    #[arg(long)]
    pub(crate) persona: Option<PathBuf>,
    /// Seed for canvas, audio and WebGL readback noise. Random when left out.
    #[arg(long)]
    pub(crate) seed: Option<u64>,
    /// IANA time zone the browser reports, such as `America/New_York`. Match it to the proxy's exit.
    #[arg(long)]
    pub(crate) timezone: Option<String>,
    /// Public IP that WebRTC reports. Match it to the proxy's exit.
    #[arg(long)]
    pub(crate) webrtc_ip: Option<String>,
    /// Language and region the browser reports, such as `de-DE`: `navigator.language`, Intl
    /// formats and Accept-Language. Match it to the proxy's exit.
    #[arg(long)]
    pub(crate) locale: Option<String>,
    /// Extra Chromium switches, after `--`.
    #[arg(last = true)]
    pub(crate) extra: Vec<String>,
}

impl Identity {
    /// The stophium switches for this identity, with a random seed when none was given.
    pub(crate) fn switches(&self) -> Vec<String> {
        let mut switches = vec![format!(
            "--stophium-seed={}",
            self.seed.unwrap_or_else(random_seed)
        )];
        if let Some(persona) = &self.persona {
            switches.push(format!("--stophium-persona={}", persona.display()));
        }
        if let Some(ip) = &self.webrtc_ip {
            switches.push(format!("--stophium-webrtc-ip={ip}"));
        }
        if let Some(locale) = &self.locale {
            switches.push(format!("--lang={locale}"));
        }
        switches.extend(self.extra.iter().cloned());
        switches
    }

    /// Environment variables Chromium needs. The time zone is read from `TZ` at startup,
    /// so every Intl and Date API in pages and workers agrees with it. On Linux Chromium
    /// ignores `--lang` and takes its locale from `LANGUAGE`, then derives Accept-Language
    /// from it as a localized install would.
    pub(crate) fn env(&self) -> Vec<(&'static str, String)> {
        let timezone = self
            .timezone
            .iter()
            .map(|timezone| ("TZ", timezone.clone()));
        let locale = self
            .locale
            .iter()
            .map(|locale| ("LANGUAGE", locale.clone()));
        timezone.chain(locale).collect()
    }
}

pub(crate) fn random_seed() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::Identity;

    #[test]
    fn identity_becomes_stophium_switches_and_tz() {
        let identity = Identity {
            seed: Some(7),
            persona: Some(PathBuf::from("/p/windows.json")),
            webrtc_ip: Some("203.0.113.7".to_owned()),
            timezone: Some("America/New_York".to_owned()),
            locale: Some("de-DE".to_owned()),
            extra: vec!["--disable-gpu".to_owned()],
            ..Identity::default()
        };
        assert_eq!(
            identity.switches(),
            [
                "--stophium-seed=7",
                "--stophium-persona=/p/windows.json",
                "--stophium-webrtc-ip=203.0.113.7",
                "--lang=de-DE",
                "--disable-gpu",
            ]
        );
        assert_eq!(
            identity.env(),
            [
                ("TZ", "America/New_York".to_owned()),
                ("LANGUAGE", "de-DE".to_owned())
            ]
        );
    }

    #[test]
    fn seed_is_random_when_left_out() {
        let switches = Identity::default().switches();
        assert_eq!(switches.len(), 1);
        assert!(switches[0].starts_with("--stophium-seed="));
    }
}
