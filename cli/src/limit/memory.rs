//! `--limit memory`: a thread that, while a command runs, reads the resident memory of each
//! renderer of the session's browser and kills one that holds more than the cap. Pages see no
//! switch and no DevTools call. `--js-flags=--max-old-space-size` would bound only the
//! JavaScript heap, and pages read that bound back as `performance.memory.jsHeapSizeLimit`.

use std::fs;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};

/// How often the watch reads the renderers' memory. A page that allocates 1 GB a second
/// passes the cap by at most a tenth of that before it is stopped.
const POLL: Duration = Duration::from_millis(100);

/// A renderer the watch killed, and the resident memory it held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Killed {
    pub(super) pid: i32,
    pub(super) resident: u64,
}

/// The running watch. Dropping it stops the thread at once.
pub(super) struct Watch {
    running: Option<Sender<()>>,
    killed: Arc<OnceLock<Killed>>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    /// Watches the renderers in the process group of the browser `group`.
    pub(super) fn start(group: i32, cap: u64) -> Self {
        let (stop, stopped) = mpsc::channel();
        let killed = Arc::new(OnceLock::new());
        let found = Arc::clone(&killed);
        let thread = thread::spawn(move || watch(group, cap, &stopped, &found));
        Self {
            running: Some(stop),
            killed,
            thread: Some(thread),
        }
    }

    /// The first renderer it killed, if any.
    pub(super) fn killed(&self) -> Option<Killed> {
        self.killed.get().copied()
    }

    /// Stops the thread and returns once it has, so it kills nothing after this.
    pub(super) fn stop(&mut self) {
        self.running.take();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop();
    }
}

fn watch(group: i32, cap: u64, stopped: &Receiver<()>, found: &OnceLock<Killed>) {
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(POLL) {
        if let Some(killed) = kill_over(group, cap) {
            found.set(killed).ok();
        }
    }
}

/// Kills every renderer in the group that holds more than `cap`, and returns one of them.
fn kill_over(group: i32, cap: u64) -> Option<Killed> {
    let mut killed = None;
    for (pid, resident) in renderers(group) {
        if resident > cap
            && Pid::from_raw(pid).is_some_and(|pid| kill_process(pid, Signal::KILL).is_ok())
        {
            killed = Some(Killed { pid, resident });
        }
    }
    killed
}

/// How a renderer's command line names it. The zygote forks renderers and rewrites their
/// command line into one string, so the switch is not an argument of its own.
const RENDERER: &[u8] = b"--type=renderer";

/// Each renderer in the process group and the memory it holds, in bytes. Chromium starts
/// every helper process in the browser's group.
pub(super) fn renderers(group: i32) -> Vec<(i32, u64)> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| process_group(*pid) == Some(group))
        .filter(|pid| {
            fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|cmdline| cmdline.windows(RENDERER.len()).any(|part| part == RENDERER))
        })
        .filter_map(|pid| Some((pid, resident(pid)?)))
        .collect()
}

/// The fifth field of `/proc/<pid>/stat`, counting the name in parentheses as the second.
fn process_group(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(2)?.parse().ok()
}

/// The memory a process holds: resident, plus what the kernel swapped out of it.
fn resident(pid: i32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kb = |field: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(field))?;
        line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()
    };
    kb("VmRSS:")?
        .checked_add(kb("VmSwap:").unwrap_or(0))?
        .checked_mul(1024)
}
