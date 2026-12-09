//! Starting Chromium with a stophium identity and finding its DevTools address.

mod cache;
mod flags;
mod library;
#[cfg(test)]
mod tests;
mod window;

use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group, test_kill_process};

use crate::allow::Capability;
use crate::block;
use crate::identity::{Identity, random_seed};
use crate::input::Pace;
use crate::limit::Limits;
use crate::proxy::Upstream;
use crate::relay::Relay;
pub(crate) use cache::{CACHE_BUSY, mention_cache, wait_free};
pub(crate) use flags::Launch;
pub(crate) use library::can_block;
use window::Screen;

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
    /// Kept in the session's record for the commands that click and type.
    pub(crate) pace: Pace,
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
            thread::sleep(POLL);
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
    let started = start(options, Output::Inherit, stop)?;
    Ok(Browser {
        child: started.child,
        profile: started.profile,
        owns_profile: started.owns_profile,
        ws_url: started.ws_url,
        shared_cache: started.shared_cache,
    })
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

/// Starts Chromium in its own process group with no terminal output, so it outlives the
/// command that started it. [`stop_group`] ends it.
pub(crate) fn launch_detached(options: &Options) -> Result<Detached, String> {
    let started = start(options, Output::Quiet, &AtomicBool::new(false))?;
    let pid = i32::try_from(started.child.id()).map_err(|error| format!("pid: {error}"))?;
    Ok(Detached {
        pid,
        profile: started.profile,
        owns_profile: started.owns_profile,
        ws_url: started.ws_url,
        shared_cache: started.shared_cache,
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
            signal_group(group, signal);
        }
        let started = Instant::now();
        while alive(group) && started.elapsed() < SHUTDOWN_GRACE {
            thread::sleep(POLL);
        }
        if !alive(group) {
            signal_group(group, Signal::KILL);
            return;
        }
    }
}

/// A process that exited but was not yet reaped by its parent counts as gone.
pub(crate) fn alive(pid: Pid) -> bool {
    test_kill_process(pid).is_ok()
        && !fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
        })
}

#[derive(Clone, Copy)]
enum Output {
    Inherit,
    Quiet,
}

struct Started {
    child: Child,
    profile: PathBuf,
    owns_profile: bool,
    ws_url: String,
    shared_cache: Option<PathBuf>,
}

fn start(options: &Options, output: Output, stop: &AtomicBool) -> Result<Started, String> {
    let device = options.identity.device()?;
    let chrome = options.identity.chrome()?;
    if options.block.is_some() {
        can_block(&chrome)?;
    }
    let (profile, owns_profile) = match &options.user_data_dir {
        Some(dir) => (dir.clone(), false),
        None => (
            fresh_profile_dir().map_err(|error| format!("profile: {error}"))?,
            true,
        ),
    };
    let ready_file = profile.join("DevToolsActivePort");
    fs::remove_file(&ready_file).ok();
    let relay = options
        .proxy
        .as_ref()
        .filter(|proxy| proxy.login.is_some())
        .map(Relay::start)
        .transpose()?;
    let options = &Options {
        proxy: relay
            .as_ref()
            .map(Relay::local)
            .or_else(|| options.proxy.clone()),
        ..options.clone()
    };
    let taken = match &options.shared_cache {
        Some(dir) => cache::take(dir)?,
        None => None,
    };
    let mut command = Command::new(&chrome);
    let cache = taken.as_ref().map(|taken| taken.dir.as_path());
    command
        .args(arguments(options, &profile, device.as_deref(), cache))
        .envs(options.identity.env())
        .process_group(0);
    if matches!(output, Output::Quiet) {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    let shared_cache = taken.as_ref().map(|taken| taken.dir.clone());
    if let Some(taken) = taken {
        command.stdin(taken.lock);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            if owns_profile {
                remove_profile(&profile);
            }
            return Err(format!("{}: {error}", chrome.display()));
        }
    };
    let followed = relay.map_or(Ok(()), |relay| relay.follow(child.id()));
    match followed.and_then(|()| wait_for_endpoint(&mut child, &ready_file, stop)) {
        Ok(ws_url) => Ok(Started {
            child,
            profile,
            owns_profile,
            ws_url,
            shared_cache,
        }),
        Err(error) => {
            drop(Browser {
                child,
                profile,
                owns_profile,
                ws_url: String::new(),
                shared_cache,
            });
            Err(error)
        }
    }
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
    if let Some(cache) = cache {
        args.push(format!("--disk-cache-dir={}", cache.display()));
    }
    if !options.headed {
        args.push("--headless".to_owned());
        args.extend(Screen::of(device).switches());
    }
    if let Some(proxy) = &options.proxy {
        args.push(format!("--proxy-server={}", proxy.server()));
    }
    args.extend(options.block.as_deref().map(block::switch));
    args.extend(options.identity.switches(device));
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
        thread::sleep(POLL);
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
pub(crate) fn remove_profile(profile: &Path) {
    let started = Instant::now();
    while profile.exists() && started.elapsed() < Duration::from_secs(5) {
        if fs::remove_dir_all(profile).is_err() {
            thread::sleep(POLL);
        }
    }
}

fn fresh_profile_dir() -> io::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("stophium-{:016x}", random_seed()));
    fs::create_dir(&dir)?;
    Ok(dir)
}
