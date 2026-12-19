//! Signals reach only processes stophium started, since a pid outlives the process it named.

use rustix::process::{Pid, Signal, WaitOptions, kill_process_group, waitpgid};

use super::{POLL, SHUTDOWN_GRACE, alive, runs_with, stat, wait_for_exit};
use crate::poll;

/// Switches every browser stophium starts carries, whatever its identity.
const LAUNCH_SWITCHES: [&str; 3] = [
    "--remote-debugging-port=0",
    "--user-data-dir=",
    "--stophium-seed=",
];

/// A process stophium spawned as the leader of its own process group, named by its pid and
/// the moment it started. The start time is `None` where the system does not report one, as
/// outside Linux, and then only the pid names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Started {
    pub(crate) pid: i32,
    /// Clock ticks after boot, field 22 of `/proc/<pid>/stat`.
    pub(crate) start_time: Option<u64>,
}

impl Started {
    /// The process `pid` names now.
    pub(crate) fn of(pid: i32) -> Self {
        Self {
            pid,
            start_time: start_time(pid),
        }
    }

    /// Ends the process group this process leads, after giving it the grace to exit on its
    /// own, unless its pid now names another process.
    pub(crate) fn stop(self) {
        if let Some(group) = self.group().filter(|_| self.still_ours()) {
            wait_for_exit(group);
            terminate(self);
        }
    }

    fn group(self) -> Option<Pid> {
        Pid::from_raw(self.pid).filter(|_| self.pid > 1)
    }

    /// Linux hands out no pid that still names a process group, so a pid no process holds
    /// leaves this process's group, if any member remains, as the one to signal.
    fn still_ours(self) -> bool {
        match (start_time(self.pid), self.start_time) {
            (Some(now), Some(then)) => now == then,
            (Some(_), None) => false,
            (None, _) => true,
        }
    }
}

fn start_time(pid: i32) -> Option<u64> {
    stat(pid, 19)?.parse().ok()
}

/// Ends a detached browser that has already received `Browser.close` over CDP, once its pid
/// verifiably names a browser stophium launched: a live process whose command line carries
/// the switches every launch adds. Anything else at that pid is left alone, as the browser
/// may be gone and its pid reused. Outside Linux there is no command line to check, so the
/// pid alone names the browser.
pub(crate) fn stop_group(pid: i32) {
    let started = Started::of(pid);
    let Some(group) = started.group() else {
        return;
    };
    let ours = alive(group) && LAUNCH_SWITCHES.iter().all(|switch| runs_with(pid, switch));
    if ours || cfg!(not(target_os = "linux")) {
        started.stop();
    }
}

pub(super) fn terminate(started: Started) {
    let Some(group) = started.group().filter(|_| started.still_ours()) else {
        return;
    };
    if alive(group) {
        kill_process_group(group, Signal::TERM).ok();
        wait_for_exit(group);
    }
    if !started.still_ours() {
        return;
    }
    kill_process_group(group, Signal::KILL).ok();
    poll::until(SHUTDOWN_GRACE, POLL, || {
        let collected = matches!(
            waitpgid(group, WaitOptions::NOHANG),
            Err(rustix::io::Errno::CHILD)
        );
        (collected && !alive(group)).then_some(())
    });
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    use rustix::process::Pid;

    use super::{Started, stop_group};

    fn spawn(program: &str, args: &[&str]) -> io::Result<(Child, i32)> {
        let child = Command::new(program).args(args).process_group(0).spawn()?;
        let pid = Pid::from_child(&child).as_raw_nonzero().get();
        Ok((child, pid))
    }

    fn running(child: &mut Child) -> bool {
        matches!(child.try_wait(), Ok(None))
    }

    #[test]
    fn stop_group_leaves_a_process_that_is_not_a_stophium_browser_running() {
        let (mut child, pid) = spawn("sleep", &["30"]).unwrap();
        stop_group(pid);
        assert!(running(&mut child));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn stop_group_ends_a_process_launched_with_the_browser_switches() {
        let switches = [
            "-c",
            "sleep 30; :",
            "sh",
            "--remote-debugging-port=0",
            "--user-data-dir=/tmp/profile",
            "--stophium-seed=7",
        ];
        let (mut child, pid) = spawn("sh", &switches).unwrap();
        stop_group(pid);
        assert!(!running(&mut child));
    }

    #[test]
    fn a_start_time_that_differs_is_refused_and_the_one_read_at_spawn_is_signaled() {
        let (mut child, pid) = spawn("sleep", &["30"]).unwrap();
        let started = Started::of(pid);
        let reused = Started {
            start_time: started.start_time.map(|time| time + 1),
            ..started
        };
        reused.stop();
        assert!(running(&mut child));
        started.stop();
        assert!(!running(&mut child));
    }
}
