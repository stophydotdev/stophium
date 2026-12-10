//! `open --keep` through the real binary: the keeper is a process of its own, which only the
//! binary itself can start.

#![cfg(target_os = "linux")]

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use rustix::net::sockopt::socket_peercred;
    use rustix::process::{Pid, Signal, kill_process};

    const PAGE: &str = "data:text/html,<p id=out>waiting</p><button>go</button>";

    /// A session of its own in a folder of its own, closed and removed when dropped.
    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir =
                std::env::temp_dir().join(format!("stophium-keep-{}-{nanos}", std::process::id()));
            fs::create_dir_all(dir.join("work")).unwrap();
            Self(fs::canonicalize(dir).unwrap())
        }

        fn run(&self, words: &[&str], cwd: &Path) -> Output {
            Command::new(env!("CARGO_BIN_EXE_stophium"))
                .args(words)
                .current_dir(cwd)
                .env("STOPHIUM_HOME", self.0.join("home"))
                .output()
                .unwrap()
        }

        /// The pid of the keeper listening on the session's socket.
        fn keeper(&self) -> Option<Pid> {
            let socket = self.0.join("home/sessions/default/keep");
            let peer = socket_peercred(UnixStream::connect(socket).ok()?).ok()?;
            Some(peer.pid)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            self.run(&["close"], &self.0);
            fs::remove_dir_all(&self.0).ok();
        }
    }

    /// Whether the process is gone, or exited and not yet reaped, within ten seconds.
    fn exits(pid: Pid) -> bool {
        (0..1000).any(|_| {
            thread::sleep(Duration::from_millis(10));
            let stat = fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero()));
            let stat = stat.unwrap_or_default();
            let state = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start());
            state.is_none_or(|state| state.starts_with('Z'))
        })
    }

    #[test]
    fn a_kept_session_prints_what_a_plain_one_does_and_its_keeper_ends_with_the_browser() {
        let home = Home::new();
        let work = home.0.join("work");
        assert!(
            home.run(&["open", "--keep", PAGE], &home.0)
                .status
                .success()
        );
        let keeper = home.keeper().expect("open --keep started no keeper");
        let lines: [&[&str]; 4] = [
            &["get", "text", "#out"],
            &["--json", "snapshot", "-i"],
            &["click", "#missing"],
            &["--json", "get", "title"],
        ];
        let kept: Vec<_> = lines.iter().map(|line| home.run(line, &work)).collect();
        let cwd = fs::read_link(format!("/proc/{}/cwd", keeper.as_raw_nonzero()));
        assert_eq!(cwd.unwrap(), work, "the keeper ran them");

        kill_process(keeper, Signal::KILL).unwrap();
        assert!(exits(keeper));
        let plain: Vec<_> = lines.iter().map(|line| home.run(line, &work)).collect();
        assert_eq!(kept, plain);
        assert!(!plain[2].status.success() && !plain[2].stderr.is_empty());

        assert!(
            home.run(&["open", "--keep", PAGE], &home.0)
                .status
                .success()
        );
        let second = home.keeper().expect("no keeper replaced the killed one");
        assert!(home.run(&["close"], &home.0).status.success());
        assert!(exits(second), "closing the session left keeper {second:?}");
    }
}
