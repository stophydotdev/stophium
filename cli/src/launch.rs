//! Starting Chromium with a stophium identity and finding its DevTools address.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

const READY_TIMEOUT: Duration = Duration::from_secs(30);
const READY_POLL: Duration = Duration::from_millis(50);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// How to start the browser.
#[derive(Debug, Clone, Default)]
pub(crate) struct Options {
    pub(crate) chrome: PathBuf,
    pub(crate) headed: bool,
    pub(crate) persona: Option<PathBuf>,
    pub(crate) seed: Option<u64>,
    pub(crate) proxy: Option<String>,
    pub(crate) timezone: Option<String>,
    pub(crate) webrtc_ip: Option<String>,
    pub(crate) user_data_dir: Option<PathBuf>,
    pub(crate) extra: Vec<String>,
}

/// A running browser. Dropping it stops Chromium and removes a profile it created.
pub(crate) struct Browser {
    child: Child,
    profile: PathBuf,
    owns_profile: bool,
    pub(crate) ws_url: String,
}

impl Browser {
    /// Whether Chromium is still running.
    pub(crate) fn running(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|status| status.is_none())
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.stop();
        if self.owns_profile {
            remove_profile(&self.profile);
        }
    }
}

impl Browser {
    /// Asks Chromium and its helper processes to shut down, then forces them after a grace
    /// period. Chromium runs in its own process group, so signalling the group reaches the
    /// network service and renderers, which would otherwise outlive a killed browser
    /// process and keep writing to the profile.
    fn stop(&mut self) {
        let group = Pid::from_child(&self.child);
        signal_group(group, Signal::TERM);
        let started = Instant::now();
        while self.running() && started.elapsed() < SHUTDOWN_GRACE {
            thread::sleep(READY_POLL);
        }
        signal_group(group, Signal::KILL);
        self.child.wait().ok();
    }
}

/// A group that already exited is the goal, so delivery errors are ignored.
fn signal_group(group: Pid, signal: Signal) {
    kill_process_group(group, signal).ok();
}

/// Starts Chromium and returns once its DevTools endpoint is listening, or with an error once
/// `stop` is set.
pub(crate) fn launch(options: &Options, stop: &AtomicBool) -> Result<Browser, String> {
    let (profile, owns_profile) = match &options.user_data_dir {
        Some(dir) => (dir.clone(), false),
        None => (
            fresh_profile_dir().map_err(|error| format!("profile: {error}"))?,
            true,
        ),
    };
    let ready_file = profile.join("DevToolsActivePort");
    fs::remove_file(&ready_file).ok();
    let mut command = Command::new(&options.chrome);
    command.args(arguments(options, &profile)).process_group(0);
    if let Some(timezone) = &options.timezone {
        command.env("TZ", timezone);
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            if owns_profile {
                remove_profile(&profile);
            }
            return Err(format!("{}: {error}", options.chrome.display()));
        }
    };
    let mut browser = Browser {
        child,
        profile,
        owns_profile,
        ws_url: String::new(),
    };
    browser.ws_url = wait_for_endpoint(&mut browser.child, &ready_file, stop)?;
    Ok(browser)
}

fn arguments(options: &Options, profile: &Path) -> Vec<String> {
    let mut args = vec![
        "--remote-debugging-port=0".to_owned(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        format!(
            "--stophium-seed={}",
            options.seed.unwrap_or_else(random_seed)
        ),
    ];
    if !options.headed {
        args.push("--headless".to_owned());
    }
    if let Some(persona) = &options.persona {
        args.push(format!("--stophium-persona={}", persona.display()));
    }
    if let Some(proxy) = &options.proxy {
        args.push(format!("--proxy-server={proxy}"));
    }
    if let Some(ip) = &options.webrtc_ip {
        args.push(format!("--stophium-webrtc-ip={ip}"));
    }
    args.extend(options.extra.iter().cloned());
    args.push("about:blank".to_owned());
    args
}

/// Chromium writes `DevToolsActivePort` only when it picks the port itself, so the port is
/// always 0.
fn wait_for_endpoint(
    child: &mut Child,
    ready_file: &Path,
    stop: &AtomicBool,
) -> Result<String, String> {
    let started = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err("stopped before chromium was ready".to_owned());
        }
        if let Ok(text) = fs::read_to_string(ready_file)
            && let Some(url) = endpoint_from(&text)
        {
            return Ok(url);
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("chromium exited before it was ready: {status}"));
        }
        if started.elapsed() > READY_TIMEOUT {
            return Err(format!(
                "chromium did not open DevTools within {} seconds",
                READY_TIMEOUT.as_secs()
            ));
        }
        thread::sleep(READY_POLL);
    }
}

/// Reads Chromium's `DevToolsActivePort` file: the port, then the browser target path.
fn endpoint_from(text: &str) -> Option<String> {
    let mut lines = text.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with("/devtools/browser/")
        .then(|| format!("ws://127.0.0.1:{port}{path}"))
}

/// Chromium's helper processes can still write to the profile for a moment after the
/// browser process exits, so removal retries until the folder is gone.
fn remove_profile(profile: &Path) {
    let started = Instant::now();
    while profile.exists() && started.elapsed() < Duration::from_secs(5) {
        if fs::remove_dir_all(profile).is_err() {
            thread::sleep(READY_POLL);
        }
    }
}

fn fresh_profile_dir() -> io::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("stophium-{:016x}", random_seed()));
    fs::create_dir(&dir)?;
    Ok(dir)
}

fn random_seed() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Options, arguments, endpoint_from};

    #[test]
    fn endpoint_needs_a_port_and_a_browser_path() {
        assert_eq!(
            endpoint_from("9222\n/devtools/browser/abc\n").as_deref(),
            Some("ws://127.0.0.1:9222/devtools/browser/abc")
        );
        assert_eq!(endpoint_from("9222\n"), None);
        assert_eq!(endpoint_from("x\n/devtools/browser/abc"), None);
        assert_eq!(endpoint_from("9222\n/json/version"), None);
    }

    #[test]
    fn identity_options_become_stophium_switches() {
        let options = Options {
            chrome: PathBuf::from("chrome"),
            seed: Some(7),
            persona: Some(PathBuf::from("/p/windows.json")),
            webrtc_ip: Some("203.0.113.7".to_owned()),
            proxy: Some("http://127.0.0.1:8080".to_owned()),
            ..Options::default()
        };
        let args = arguments(&options, Path::new("/tmp/profile"));
        for expected in [
            "--remote-debugging-port=0",
            "--user-data-dir=/tmp/profile",
            "--stophium-seed=7",
            "--headless",
            "--stophium-persona=/p/windows.json",
            "--stophium-webrtc-ip=203.0.113.7",
            "--proxy-server=http://127.0.0.1:8080",
        ] {
            assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
        }
    }

    #[test]
    fn headed_drops_headless_and_seed_is_always_set() {
        let options = Options {
            chrome: PathBuf::from("chrome"),
            headed: true,
            ..Options::default()
        };
        let args = arguments(&options, Path::new("/tmp/profile"));
        assert!(!args.iter().any(|arg| arg == "--headless"));
        assert!(args.iter().any(|arg| arg.starts_with("--stophium-seed=")));
    }
}
