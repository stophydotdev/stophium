//! `record` and `trace` through the real binary: `start` runs a recorder as a process of its
//! own, which only the binary itself can do.

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use rustix::process::{Pid, Signal, kill_process_group};
    use serde_json::Value;

    const PAGE: &str = "data:text/html,<style>@keyframes slide{to{transform:translateX(300px)}}\
        div{width:50px;height:50px;background:red;\
        animation:slide%201s%20linear%20infinite%20alternate}\
        </style><div></div><p style=height:3000px>tall</p>";

    /// A session of its own in a folder of its own, closed and removed when dropped.
    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir()
                .join(format!("stophium-recording-{}-{nanos}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// The command's JSON, which a failure prints on stdout too.
        fn json(&self, words: &[&str]) -> Value {
            let out = Command::new(env!("CARGO_BIN_EXE_stophium"))
                .arg("--json")
                .args(words)
                .current_dir(&self.0)
                .env("STOPHIUM_HOME", self.0.join("home"))
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|error| panic!("{words:?}: {error}: {stderr}"))
        }

        /// Starts recording to `video` and waits until the recorder saved a frame, so stopping
        /// it has something to keep; returns the recorder's pid.
        fn recording(&self, video: &str) -> i64 {
            let started = self.json(&["record", "start", video]);
            let first = self
                .0
                .join(video)
                .with_extension("frames")
                .join("000001.jpg");
            assert!(eventually(|| first.is_file()), "no frame: {started}");
            started["pid"].as_i64().unwrap()
        }

        /// Stops the recording and checks it kept a video, or else the frames, for want of
        /// ffmpeg.
        fn stopped(&self) {
            let stopped = self.json(&["record", "stop"]);
            let video = stopped["path"]
                .as_str()
                .map(|video| fs::read(video).unwrap());
            let webm = video.is_some_and(|video| video.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]));
            let frames = stopped["list"]
                .as_str()
                .is_some_and(|list| Path::new(list).is_file());
            assert!(webm || frames, "{stopped}");
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            self.json(&["close"]);
            fs::remove_dir_all(&self.0).ok();
        }
    }

    /// Whether `done` comes true within a minute.
    fn eventually(done: impl Fn() -> bool) -> bool {
        let waited = || {
            thread::sleep(Duration::from_millis(100));
            false
        };
        (0..600).any(|_| done() || waited())
    }

    /// Whether the process is not running: gone, or exited and not yet reaped.
    fn exited(pid: i64) -> bool {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let rest = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start());
        rest.is_none_or(|rest| rest.starts_with('Z'))
    }

    #[test]
    fn a_video_and_a_trace_are_saved_when_stopped_and_stay_inside_the_working_directory() {
        let home = Home::new();
        home.json(&["open", PAGE]);
        let denied = home.json(&["record", "start", "../escape.webm"]);
        assert_eq!(denied["error"]["code"], "stophium.denied");

        home.json(&["trace", "start"]);
        home.recording("flow.webm");
        let twice = home.json(&["record", "start", "other.webm"]);
        assert_eq!(twice["error"]["code"], "stophium.usage");
        home.json(&["scroll", "down", "300"]);
        home.stopped();
        home.json(&["trace", "stop", "trace.json"]);
        let trace: Value =
            serde_json::from_slice(&fs::read(home.0.join("trace.json")).unwrap()).unwrap();
        assert!(trace["traceEvents"].as_array().unwrap().len() > 100);
        assert_eq!(
            home.json(&["record", "stop"])["error"]["code"],
            "stophium.not_recording"
        );
    }

    #[test]
    fn no_recorder_outlives_its_session_or_its_browser() {
        let home = Home::new();
        home.json(&["open", PAGE]);
        let closed = home.recording("closed.webm");
        home.json(&["close"]);
        assert!(
            eventually(|| exited(closed)),
            "closing the session left recorder {closed}"
        );
        home.stopped();

        home.json(&["open", PAGE]);
        let killed = home.recording("killed.webm");
        let record = fs::read(home.0.join("home/sessions/default.json")).unwrap();
        let browser = serde_json::from_slice::<Value>(&record).unwrap()["pid"]
            .as_i64()
            .unwrap();
        kill_process_group(
            Pid::from_raw(i32::try_from(browser).unwrap()).unwrap(),
            Signal::KILL,
        )
        .unwrap();
        assert!(
            eventually(|| exited(killed)),
            "killing the browser left recorder {killed}"
        );
        home.stopped();
    }
}
