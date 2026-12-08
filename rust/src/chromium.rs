//! Starting the Chromium process with a stophium identity and finding its DevTools address.

use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, geteuid, kill_process_group};

use crate::error::{Error, Result};
use crate::identity::{Identity, random_seed};

const READY_TIMEOUT: Duration = Duration::from_secs(30);
const READY_POLL: Duration = Duration::from_millis(50);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// How to start the browser.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The binary and the identity it presents.
    pub identity: Identity,
    /// Show a window instead of running headless.
    pub headed: bool,
    /// Proxy server, such as `http://host:port`. Chromium takes no credentials here.
    pub proxy: Option<String>,
    /// Keep the profile in this folder. A fresh profile is made and removed otherwise.
    pub user_data_dir: Option<PathBuf>,
}

/// A running Chromium process. Dropping it stops Chromium and removes a profile it created.
pub struct Chromium {
    child: Child,
    profile: PathBuf,
    owns_profile: bool,
    ws_url: String,
}

impl Chromium {
    /// Starts Chromium and returns once its DevTools endpoint is listening, or with an error
    /// once `stop` is set.
    ///
    /// Run as root, as in most containers, Chromium refuses to start with its sandbox, so
    /// it gets `--no-sandbox` there.
    ///
    /// # Errors
    ///
    /// [`Error::Launch`] when the binary does not start, exits before DevTools is ready, or
    /// `stop` is set first.
    pub fn spawn(options: &Options, stop: &AtomicBool) -> Result<Self> {
        let (profile, owns_profile) = match &options.user_data_dir {
            Some(dir) => (dir.clone(), false),
            None => (
                fresh_profile_dir().map_err(|error| Error::Launch(format!("profile: {error}")))?,
                true,
            ),
        };
        let ready_file = profile.join("DevToolsActivePort");
        fs::remove_file(&ready_file).ok();
        let chrome = &options.identity.chrome;
        let spawned = Command::new(chrome)
            .args(arguments(options, &profile))
            .envs(options.identity.env())
            .process_group(0)
            .spawn();
        if spawned.is_err() && owns_profile {
            remove_profile(&profile);
        }
        let child =
            spawned.map_err(|error| Error::Launch(format!("{}: {error}", chrome.display())))?;
        let mut chromium = Self {
            child,
            profile,
            owns_profile,
            ws_url: String::new(),
        };
        chromium.ws_url = wait_for_endpoint(&mut chromium.child, &ready_file, stop)?;
        Ok(chromium)
    }

    /// The browser's DevTools WebSocket address.
    #[must_use]
    pub fn ws_url(&self) -> &str {
        &self.ws_url
    }

    /// Whether Chromium is still running.
    pub fn running(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|status| status.is_none())
    }
}

impl Drop for Chromium {
    fn drop(&mut self) {
        self.stop();
        if self.owns_profile {
            remove_profile(&self.profile);
        }
    }
}

impl Chromium {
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

fn arguments(options: &Options, profile: &Path) -> Vec<String> {
    let mut args = vec![
        "--remote-debugging-port=0".to_owned(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
    ];
    if !options.headed {
        args.push("--headless".to_owned());
    }
    if let Some(proxy) = &options.proxy {
        args.push(format!("--proxy-server={proxy}"));
    }
    if geteuid().is_root() {
        args.push("--no-sandbox".to_owned());
    }
    args.extend(options.identity.switches());
    args.push("about:blank".to_owned());
    args
}

/// Chromium writes `DevToolsActivePort` only when it picks the port itself, so the port is
/// always 0.
fn wait_for_endpoint(child: &mut Child, ready_file: &Path, stop: &AtomicBool) -> Result<String> {
    let started = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(Error::Launch(
                "stopped before chromium was ready".to_owned(),
            ));
        }
        if let Ok(text) = fs::read_to_string(ready_file)
            && let Some(url) = endpoint_from(&text)
        {
            return Ok(url);
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(Error::Launch(format!(
                "chromium exited before it was ready: {status}"
            )));
        }
        if started.elapsed() > READY_TIMEOUT {
            return Err(Error::Launch(format!(
                "chromium did not open DevTools within {} seconds",
                READY_TIMEOUT.as_secs()
            )));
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Options, arguments, endpoint_from};
    use crate::identity::Identity;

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
    fn serve_adds_its_own_switches_around_the_identity() {
        let options = Options {
            identity: Identity {
                seed: Some(7),
                ..Identity::default()
            },
            proxy: Some("http://127.0.0.1:8080".to_owned()),
            ..Options::default()
        };
        let args = arguments(&options, Path::new("/tmp/profile"));
        for expected in [
            "--remote-debugging-port=0",
            "--user-data-dir=/tmp/profile",
            "--headless",
            "--proxy-server=http://127.0.0.1:8080",
            "--stophium-seed=7",
        ] {
            assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
        }
        assert_eq!(args.last().map(String::as_str), Some("about:blank"));
    }

    #[test]
    fn headed_drops_headless() {
        let options = Options {
            headed: true,
            ..Options::default()
        };
        let args = arguments(&options, Path::new("/tmp/profile"));
        assert!(!args.iter().any(|arg| arg == "--headless"));
    }
}
