//! Signals reach only processes stophium started, since a pid outlives the process it named.

use std::fs;

use rustix::process::{Pid, Signal, WaitOptions, kill_process, kill_process_group, waitpgid};

use super::{POLL, SHUTDOWN_GRACE, alive, runs_with, wait_for_exit};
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
        if let Some((group, members)) = self.members() {
            wait_for_exit(group);
            end(self, group, &members);
        }
    }

    fn group(self) -> Option<Pid> {
        Pid::from_raw(self.pid).filter(|_| self.pid > 1)
    }

    /// Only a start time read now that equals the recorded one proves the pid is ours. A pid
    /// no process holds proves nothing about its group: once the group empties, its number can
    /// lead a new one. Outside Linux there is no start time, and the pid alone names it.
    fn still_ours(self) -> bool {
        ours(start_time(self.pid), self.start_time)
    }

    /// The group, and every process in it with the start time it has now, while the leader is
    /// verifiably ours. Once the leader is gone, only these members are signaled, each while
    /// its own start time still matches.
    fn members(self) -> Option<(Pid, Vec<Self>)> {
        let group = self.group().filter(|_| self.still_ours())?;
        let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
        let pids = entries.filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok());
        let members = pids.filter_map(|pid| match group_and_start(pid)? {
            (leader, start_time) if leader == self.pid => Some(Self {
                pid,
                start_time: Some(start_time),
            }),
            _ => None,
        });
        Some((group, members.collect()))
    }

    fn lives(self) -> bool {
        self.still_ours() && Pid::from_raw(self.pid).is_some_and(alive)
    }
}

fn ours(now: Option<u64>, recorded: Option<u64>) -> bool {
    match (now, recorded) {
        (Some(now), Some(then)) => now == then,
        (None, None) => cfg!(not(target_os = "linux")),
        _ => false,
    }
}

fn start_time(pid: i32) -> Option<u64> {
    group_and_start(pid).map(|(_, start_time)| start_time)
}

/// Fields 5 and 22 of `/proc/<pid>/stat`, read at once so both describe the same process.
fn group_and_start(pid: i32) -> Option<(i32, u64)> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some((fields.get(2)?.parse().ok()?, fields.get(19)?.parse().ok()?))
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
    if let Some((group, members)) = started.members() {
        end(started, group, &members);
    }
}

fn end(started: Started, group: Pid, members: &[Started]) {
    signal(started, group, members, Signal::TERM);
    wait_for_exit(group);
    signal(started, group, members, Signal::KILL);
    poll::until(SHUTDOWN_GRACE, POLL, || {
        let collected = matches!(
            waitpgid(group, WaitOptions::NOHANG),
            Err(rustix::io::Errno::CHILD)
        );
        (collected && !members.iter().any(|member| member.lives())).then_some(())
    });
}

fn signal(started: Started, group: Pid, members: &[Started], signal: Signal) {
    if started.still_ours() {
        kill_process_group(group, signal).ok();
        return;
    }
    for member in members.iter().filter(|member| member.still_ours()) {
        if let Some(pid) = Pid::from_raw(member.pid) {
            kill_process(pid, signal).ok();
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    use rustix::process::Pid;

    use super::{Started, ours, stop_group};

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

    #[test]
    fn only_a_start_time_read_now_that_matches_the_recorded_one_counts_as_ours() {
        assert!(ours(Some(5), Some(5)));
        let refused = [
            (Some(6), Some(5)),
            (None, Some(5)),
            (Some(5), None),
            (None, None),
        ];
        for (now, recorded) in refused {
            assert!(!ours(now, recorded), "{now:?} {recorded:?}");
        }
    }
}
