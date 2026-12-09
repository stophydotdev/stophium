//! `record` and `trace` through the real binary: `start` runs a recorder as a process of its
//! own, which only the binary itself can do.

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use rustix::process::{Pid, Signal, kill_process_group};
    use serde_json::Value;

    const PAGE: &str = "data:text/html,<style>@keyframes slide{to{transform:translateX(300px)}}\
        div{width:50px;height:50px;background:red;\
        animation:slide%201s%20linear%20infinite%20alternate}\
        </style><div></div><p style=height:3000px>tall</p>";

    /// A session of its own in a folder of its own, closed and removed when dropped.
    struct Home {
        dir: PathBuf,
    }

    impl Home {
        fn new() -> Self {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let name = format!(
                "stophium-recording-{}-{}",
                std::process::id(),
                nanos.as_nanos()
            );
            let dir = std::env::temp_dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }

        fn run(&self, words: &[&str]) -> Output {
            Command::new(env!("CARGO_BIN_EXE_stophium"))
                .arg("--json")
                .args(words)
                .current_dir(&self.dir)
                .env("STOPHIUM_HOME", self.dir.join("home"))
                .output()
                .unwrap()
        }

        /// The command's JSON, which a failure prints on stdout too.
        fn json(&self, words: &[&str]) -> Value {
            let out = self.run(words);
            let stderr = String::from_utf8_lossy(&out.stderr);
            serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|error| panic!("{words:?}: {error}: {stderr}"))
        }

        fn browser_group(&self) -> Pid {
            let record = fs::read_to_string(self.dir.join("home/sessions/default.json")).unwrap();
            let record: Value = serde_json::from_str(&record).unwrap();
            Pid::from_raw(i32::try_from(record["pid"].as_i64().unwrap()).unwrap()).unwrap()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            self.run(&["close"]);
            fs::remove_dir_all(&self.dir).ok();
        }
    }

    fn pid(started: &Value) -> i64 {
        started["pid"]
            .as_i64()
            .unwrap_or_else(|| panic!("not started: {started}"))
    }

    /// Whether the process was not running: gone, or exited and not yet reaped.
    fn exited(pid: i64) -> bool {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let rest = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start());
        rest.is_none_or(|rest| rest.starts_with('Z'))
    }

    /// Waits up to a minute for the process to go.
    fn goes(pid: i64) -> bool {
        let waits = || {
            thread::sleep(Duration::from_millis(50));
            false
        };
        (0..1200).any(|_| exited(pid) || waits())
    }

    /// Waits until the recorder has saved a frame of `video`, so stopping it has something to keep.
    fn has_frame(home: &Home, video: &str) -> bool {
        let first = home
            .dir
            .join(video)
            .with_extension("frames")
            .join("000001.jpg");
        let waits = || {
            thread::sleep(Duration::from_millis(100));
            false
        };
        (0..300).any(|_| first.is_file() || waits())
    }

    /// Whether `stopped` describes a video, or else the frames kept for want of ffmpeg.
    fn assert_recorded(stopped: &Value) {
        if let Some(video) = stopped["path"].as_str() {
            assert_eq!(fs::read(video).unwrap()[..4], [0x1A, 0x45, 0xDF, 0xA3]);
        } else {
            let list = stopped["list"]
                .as_str()
                .unwrap_or_else(|| panic!("{stopped}"));
            assert!(Path::new(list).is_file(), "{stopped}");
        }
    }

    #[test]
    fn a_video_and_a_trace_are_saved_when_stopped_and_stay_inside_the_working_directory() {
        let home = Home::new();
        home.json(&["open", PAGE]);
        let denied = home.json(&["record", "start", "../escape.webm"]);
        assert_eq!(denied["error"]["code"], "stophium.denied");

        home.json(&["record", "start", "flow.webm"]);
        home.json(&["trace", "start"]);
        let twice = home.json(&["record", "start", "other.webm"]);
        assert_eq!(twice["error"]["code"], "stophium.usage");
        home.json(&["scroll", "down", "300"]);
        assert!(has_frame(&home, "flow.webm"));
        assert_recorded(&home.json(&["record", "stop"]));
        home.json(&["trace", "stop", "trace.json"]);
        let text = fs::read_to_string(home.dir.join("trace.json")).unwrap();
        let trace: Value = serde_json::from_str(&text).unwrap();
        assert!(trace["traceEvents"].as_array().unwrap().len() > 100);
        let again = home.json(&["record", "stop"]);
        assert_eq!(again["error"]["code"], "stophium.not_recording");
    }

    #[test]
    fn no_recorder_outlives_its_session_or_its_browser() {
        let home = Home::new();
        home.json(&["open", PAGE]);
        let closed = pid(&home.json(&["record", "start", "closed.webm"]));
        assert!(has_frame(&home, "closed.webm"));
        home.json(&["close"]);
        assert!(goes(closed), "closing the session left recorder {closed}");
        assert_recorded(&home.json(&["record", "stop"]));

        home.json(&["open", PAGE]);
        let killed = pid(&home.json(&["record", "start", "killed.webm"]));
        assert!(has_frame(&home, "killed.webm"));
        kill_process_group(home.browser_group(), Signal::KILL).unwrap();
        assert!(goes(killed), "killing the browser left recorder {killed}");
        assert_recorded(&home.json(&["record", "stop"]));
    }
}
