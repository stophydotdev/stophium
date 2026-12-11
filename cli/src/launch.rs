//! Starting Chromium with a stophium identity and finding its DevTools address.

mod cache;
mod flags;
#[cfg(test)]
mod tests;
mod window;

use std::fs;
use std::mem::ManuallyDrop;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group, test_kill_process};

use crate::allow::Capability;
use crate::identity::{Identity, random_seed};
use crate::limit::Limits;
use crate::proxy::{Relay, Upstream};
use crate::{block, poll};
pub(crate) use cache::{CACHE_BUSY, mention_cache, wait_free};
pub(crate) use flags::Launch;

const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a wait for Chromium to start, to exit or to let go of its profile checks again.
/// Each check is a file read or a signal, so checking often costs little and ends the wait
/// sooner.
const POLL: Duration = Duration::from_millis(5);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// How to start the browser.
#[derive(Debug, Clone, Default)]
pub(crate) struct Options {
    pub(crate) identity: Identity,
    pub(crate) headed: bool,
    pub(crate) proxy: Option<Upstream>,
    pub(crate) user_data_dir: Option<PathBuf>,
    /// Kept in the session's record; the browser itself never sees it.
    pub(crate) allowed: Vec<Capability>,
    /// Kept in the session's record; each command keeps to them.
    pub(crate) limits: Limits,
    /// The HTTP cache folder every session shares, used when no other browser holds it.
    pub(crate) shared_cache: Option<PathBuf>,
    /// The compiled `--block` engine file.
    pub(crate) block: Option<PathBuf>,
}

/// A running browser. Dropping it stops Chromium and removes a profile it created.
pub(crate) struct Browser {
    child: Child,
    profile: PathBuf,
    owns_profile: bool,
    pub(crate) ws_url: String,
    /// The shared cache it holds, if it got it.
    pub(crate) shared_cache: Option<PathBuf>,
}

impl Browser {
    /// Whether Chromium is still running.
    pub(crate) fn running(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|status| status.is_none())
    }

    /// Chromium's process id.
    pub(crate) fn pid(&self) -> Pid {
        Pid::from_child(&self.child)
    }
}

/// Asks Chromium and its helper processes to shut down, then forces them after a grace
/// period. Chromium runs in its own process group, so signalling the group reaches the
/// network service and renderers, which would otherwise outlive a killed browser process and
/// keep writing to the profile. A group that already exited is the goal, so delivery errors
/// are ignored.
impl Drop for Browser {
    fn drop(&mut self) {
        let group = Pid::from_child(&self.child);
        kill_process_group(group, Signal::TERM).ok();
        poll::until(SHUTDOWN_GRACE, POLL, || (!self.running()).then_some(()));
        kill_process_group(group, Signal::KILL).ok();
        self.child.wait().ok();
        if self.owns_profile {
            remove_profile(&self.profile);
        }
    }
}

/// Starts Chromium and returns once its DevTools endpoint is listening, or with an error once
/// `stop` is set.
pub(crate) fn launch(options: &Options, stop: &AtomicBool) -> Result<Browser, String> {
    start(options, false, stop)
}

/// A browser that keeps running after this process exits, for a named session.
#[derive(Debug)]
pub(crate) struct Detached {
    pub(crate) pid: i32,
    pub(crate) profile: PathBuf,
    pub(crate) owns_profile: bool,
    pub(crate) ws_url: String,
    pub(crate) shared_cache: Option<PathBuf>,
}

/// [`launch_detached`]'s start, without waiting for DevTools: [`ready`] waits. Dropping the
/// browser stops it.
pub(crate) fn spawn_quiet(options: &Options) -> Result<Browser, String> {
    spawn(options, true)
}

/// Starts Chromium in its own process group with no terminal output, so it outlives the
/// command that started it. [`stop_group`] ends it.
pub(crate) fn launch_detached(options: &Options) -> Result<Detached, String> {
    let browser = start(options, true, &AtomicBool::new(false))?;
    let pid = i32::try_from(browser.child.id()).map_err(|error| format!("pid: {error}"))?;
    let browser = ManuallyDrop::new(browser);
    Ok(Detached {
        pid,
        profile: browser.profile.clone(),
        owns_profile: browser.owns_profile,
        ws_url: browser.ws_url.clone(),
        shared_cache: browser.shared_cache.clone(),
    })
}

/// Stops a browser that [`launch_detached`] started, possibly in another process. The
/// caller has already asked it to close, so this first waits for it to exit on its own,
/// then asks its group with a signal, then forces it, each after the grace period.
pub(crate) fn stop_group(pid: i32) {
    let Some(group) = Pid::from_raw(pid) else {
        return;
    };
    for signal in [None, Some(Signal::TERM), Some(Signal::KILL)] {
        if let Some(signal) = signal {
            kill_process_group(group, signal).ok();
        }
        if poll::until(SHUTDOWN_GRACE, POLL, || (!alive(group)).then_some(())).is_some() {
            kill_process_group(group, Signal::KILL).ok();
            return;
        }
    }
}

/// A process that exited but was not yet reaped by its parent counts as gone.
pub(crate) fn alive(pid: Pid) -> bool {
    test_kill_process(pid).is_ok() && stat(pid.as_raw_nonzero().get(), 0).as_deref() != Some("Z")
}

/// Field `index` of `/proc/<pid>/stat` after the process's name, which may hold spaces: 0 is
/// its state, 2 its process group.
pub(crate) fn stat(pid: i32, index: usize) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    Some(
        stat.rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(index)?
            .to_owned(),
    )
}

/// Whether process `pid`'s command line holds `text`; `None` without `/proc`, as on macOS.
pub(crate) fn runs_with(pid: i32, text: &str) -> Option<bool> {
    let words = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(
        words
            .windows(text.len())
            .any(|part| part == text.as_bytes()),
    )
}

/// Fails unless the browser at `chrome` loads `--stophium-block`: stophium's Chromium keeps
/// `libstophium_block` beside its binary, and any other browser ignores the switch and blocks
/// nothing.
pub(crate) fn can_block(chrome: &Path) -> Result<(), String> {
    let binary = fs::canonicalize(chrome).unwrap_or_else(|_| chrome.to_owned());
    let dir = binary.parent().unwrap_or_else(|| Path::new("."));
    let libraries = ["libstophium_block.so", "libstophium_block.dylib"];
    if libraries.iter().any(|library| dir.join(library).is_file()) {
        return Ok(());
    }
    Err(format!(
        "--block needs stophium's Chromium, and {} has no libstophium_block beside it: run \
         `stophium install`, or drop --block",
        chrome.display()
    ))
}

/// [`spawn`], then [`ready`].
fn start(options: &Options, quiet: bool, stop: &AtomicBool) -> Result<Browser, String> {
    let mut browser = spawn(options, quiet)?;
    ready(&mut browser, stop, READY_TIMEOUT)?;
    Ok(browser)
}

/// Refuses `--block` before the proxy relay or the shared cache is taken, and makes a fresh
/// profile only once both are.
fn spawn(options: &Options, quiet: bool) -> Result<Browser, String> {
    let device = options.identity.device()?;
    let chrome = options.identity.chrome()?;
    if options.block.is_some() {
        can_block(&chrome)?;
    }
    let login = options.proxy.as_ref().filter(|proxy| proxy.login.is_some());
    let relay = login.map(Relay::bind).transpose()?;
    let shared = options.shared_cache.as_deref();
    let lock = shared.map(cache::take).transpose()?.flatten();
    let shared_cache = options.shared_cache.clone().filter(|_| lock.is_some());
    let fresh = || {
        let dir = std::env::temp_dir().join(format!("stophium-{:016x}", random_seed()));
        fs::create_dir(&dir).map(|()| (dir, true))
    };
    let given = options.user_data_dir.clone().map(|dir| (dir, false));
    let made = given.map_or_else(fresh, Ok);
    let (profile, owns_profile) = made.map_err(|error| format!("profile: {error}"))?;
    let ready_file = profile.join("DevToolsActivePort");
    fs::remove_file(&ready_file).ok();
    let mut options = options.clone();
    options.proxy = relay.as_ref().map(Relay::local).or(options.proxy);
    let cache = shared_cache.as_deref();
    let mut command = Command::new(&chrome);
    let arguments = arguments(&options, &profile, device.as_deref(), cache);
    command
        .args(arguments)
        .envs(options.identity.env())
        .process_group(0);
    if quiet {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    if let Some(lock) = lock {
        command.stdin(lock);
    }
    let child = command.spawn().map_err(|error| {
        if owns_profile {
            remove_profile(&profile);
        }
        format!("{}: {error}", chrome.display())
    })?;
    let ws_url = String::new();
    let browser = Browser {
        child,
        profile,
        owns_profile,
        ws_url,
        shared_cache,
    };
    if let Some(relay) = relay {
        relay.start(browser.child.id())?;
    }
    Ok(browser)
}

fn arguments(
    options: &Options,
    profile: &Path,
    device: Option<&Path>,
    cache: Option<&Path>,
) -> Vec<String> {
    let mut args = vec![
        "--remote-debugging-port=0".to_owned(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
    ];
    args.extend(cache.map(|cache| format!("--disk-cache-dir={}", cache.display())));
    if !options.headed {
        args.push("--headless".to_owned());
        args.extend(window::switches(device));
    }
    let proxy = options.proxy.as_ref().map(Upstream::server);
    args.extend(proxy.map(|server| format!("--proxy-server={server}")));
    args.extend(options.block.as_deref().map(block::switch));
    args.extend(options.identity.switches(device));
    args.push("about:blank".to_owned());
    args
}

/// Waits up to `limit`, or until `stop` is set, for the browser to open DevTools; keeps its
/// address. Chromium writes `DevToolsActivePort` only when it picks the port itself, so the
/// port is always 0.
pub(crate) fn ready(
    browser: &mut Browser,
    stop: &AtomicBool,
    limit: Duration,
) -> Result<(), String> {
    let ready = browser.profile.join("DevToolsActivePort");
    let endpoint = poll::until(limit, POLL, || {
        if stop.load(Ordering::SeqCst) {
            return Some(Err("stopped before chromium was ready".to_owned()));
        }
        let written = fs::read_to_string(&ready).ok();
        if let Some(url) = written.as_deref().and_then(endpoint_from) {
            return Some(Ok(url));
        }
        let exited = browser.child.try_wait().ok().flatten();
        exited.map(|status| Err(format!("chromium exited before it was ready: {status}")))
    });
    let late = format!("chromium did not open DevTools within {limit:?}");
    browser.ws_url = endpoint.unwrap_or(Err(late))?;
    Ok(())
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
pub(crate) fn remove_profile(profile: &Path) {
    poll::until(SHUTDOWN_GRACE, POLL, || {
        fs::remove_dir_all(profile).ok();
        (!profile.exists()).then_some(())
    });
}
