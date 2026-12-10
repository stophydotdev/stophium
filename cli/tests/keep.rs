//! `open --keep` through the real binary: the keeper is a process of its own, which only the
//! binary itself can start.

#![cfg(target_os = "linux")]

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use rustix::net::sockopt::socket_peercred;
    use rustix::process::{Pid, Signal, kill_process};
    use serde_json::Value;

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

        fn start(&self, words: &[&str], cwd: &Path) -> Child {
            Command::new(env!("CARGO_BIN_EXE_stophium"))
                .args(words)
                .current_dir(cwd)
                .env("STOPHIUM_HOME", self.0.join("home"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        }

        fn run(&self, words: &[&str], cwd: &Path) -> Output {
            self.start(words, cwd).wait_with_output().unwrap()
        }

        fn text(&self, words: &[&str]) -> String {
            String::from_utf8(self.run(words, &self.0).stdout).unwrap()
        }

        fn socket(&self) -> PathBuf {
            self.0.join("home/sessions/default/keep")
        }

        /// The pid of the keeper listening on the session's socket.
        fn keeper(&self) -> Option<Pid> {
            let peer = socket_peercred(UnixStream::connect(self.socket()).ok()?).ok()?;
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

    /// Two guards answering one dialog race, so each case runs a few times.
    #[test]
    fn a_planned_answer_holds_while_the_keeper_is_busy_and_for_commands_it_declines() {
        let home = Home::new();
        let page = "data:text/html,<p id=out></p><script>out.textContent = confirm('load?')\
                    </script><button id=ask onclick=\"out.textContent = confirm('ask?')\">";
        let opened = home.run(&["open", "--keep", page], &home.0);
        assert!(opened.status.success());
        let read = || home.text(&["get", "text", "#out"]);
        read();
        for _ in 0..4 {
            home.run(&["dialog", "accept"], &home.0);
            let busy = UnixStream::connect(home.socket()).unwrap();
            let click = home.start(&["click", "#ask"], &home.0);
            thread::sleep(Duration::from_millis(200));
            drop(busy);
            click.wait_with_output().unwrap();
            assert_eq!(read(), "true\n", "while the keeper was busy");

            home.run(&["dialog", "accept"], &home.0);
            home.run(&["open", page], &home.0);
            assert_eq!(read(), "true\n", "for an open, which it declines");
        }
    }

    #[test]
    fn closing_the_session_ends_a_keeper_in_the_middle_of_a_command() {
        let home = Home::new();
        assert!(
            home.run(&["open", "--keep", PAGE], &home.0)
                .status
                .success()
        );
        let keeper = home.keeper().unwrap();
        let waiting = home.start(&["--json", "wait", "20000"], &home.0);
        thread::sleep(Duration::from_millis(500));
        let closed = Instant::now();
        assert!(home.run(&["close"], &home.0).status.success());
        let waited = waiting.wait_with_output().unwrap();
        assert!(
            closed.elapsed() < Duration::from_secs(10),
            "the command ran on"
        );
        assert!(exits(keeper), "closing the session left keeper {keeper:?}");
        let failure: Value = serde_json::from_slice(&waited.stdout).unwrap();
        assert_eq!(failure["error"]["code"], "stophium.protocol");
        assert_eq!(failure["error"]["ran"], "maybe");
    }

    /// The keeper takes no other command while one it declined runs, also from a caller that
    /// cannot hand it over, and so a planned answer outlasts that command's write of the record.
    #[test]
    fn a_declined_command_has_the_session_until_it_ends() {
        let home = Home::new();
        let page = "data:text/html,<p id=out></p>\
                    <button id=ask onclick=\"out.textContent = confirm('ask?')\">";
        let opened = home.run(&["open", "--keep", "--allow", "eval,files", page], &home.0);
        assert!(opened.status.success());
        let mut eval = home.start(&["eval", "--file", "/dev/stdin"], &home.0);
        thread::sleep(Duration::from_secs(1));
        let odd = home.0.join(OsStr::from_bytes(b"\xff"));
        fs::create_dir(&odd).unwrap();
        let mut waiting = [
            home.start(&["dialog", "accept"], &home.0),
            home.start(&["get", "title"], &odd),
            home.start(&["close", "--context", "none"], &home.0),
        ];
        thread::sleep(Duration::from_millis(500));
        for child in &mut waiting {
            let ran = child.try_wait().unwrap();
            assert!(ran.is_none(), "{ran:?} beside the declined eval");
        }
        eval.stdin.take().unwrap().write_all(b"1").unwrap();
        assert!(eval.wait_with_output().unwrap().status.success());
        let [accepted, title, _] = waiting.map(|child| child.wait_with_output().unwrap());
        assert!(accepted.status.success() && title.status.success());
        home.run(&["click", "#ask"], &home.0);
        assert_eq!(home.text(&["get", "text", "#out"]), "true\n");
    }

    #[test]
    fn a_stopped_keeper_fails_commands_and_keeps_its_lock_across_close_and_open() {
        let home = Home::new();
        let open = || {
            home.run(&["open", "--keep", PAGE], &home.0)
                .status
                .success()
        };
        assert!(open());
        let keeper = home.keeper().unwrap();
        kill_process(keeper, Signal::STOP).unwrap();
        let mut asked = home.start(&["--json", "get", "title"], &home.0);
        let ended = (0..1500).find_map(|_| {
            thread::sleep(Duration::from_millis(10));
            asked.try_wait().unwrap()
        });
        let reopened = home.run(&["close"], &home.0).status.success() && open();
        let second = home.keeper();
        kill_process(keeper, Signal::CONT).unwrap();
        assert!(ended.is_some(), "the command waited on the stopped keeper");
        assert!(
            reopened && second.is_none(),
            "a second keeper {second:?} beside the first"
        );
        assert!(exits(keeper));
        let output = asked.wait_with_output().unwrap();
        let failure: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(failure["error"]["code"], "stophium.protocol");
        assert_eq!(failure["error"]["ran"], "no");
    }
}
