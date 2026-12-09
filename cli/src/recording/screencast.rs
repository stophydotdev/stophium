//! The video recorder: Chromium's screencast frames, saved as they arrive and made into a video
//! when the recording ends.
//!
//! The screencast reaches the page through its own DevTools session and runs no script in it.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;

use super::{MAX_BYTES, MAX_RUN, ready};
use crate::cdp::{Connection, Event};
use crate::failure::{Code, Failure, Result};

/// How often a recorder with no frames to save looks at whether it was told to stop.
const TICK: Duration = Duration::from_millis(250);

/// The least time a frame is shown, so two frames never share a timestamp.
const LEAST_SHOWN: f64 = 0.001;

/// The frames' list, in ffmpeg's concat format: each frame's file and how long it is shown. The
/// `framerate` option gives each image the millisecond clock concat keeps time in, which is
/// otherwise 25 frames a second.
pub(super) const LIST: &str = "frames.ffconcat";

/// Where a recording's frames go until ffmpeg has made the video from them. They stay when it
/// cannot.
pub(super) fn frames_dir(video: &Path) -> PathBuf {
    video.with_extension("frames")
}

/// Records the tab until `stop` is set, the tab or the browser goes away, or a limit passes,
/// then makes the video.
pub(super) fn run(ws_url: &str, tab: &str, video: &Path, stop: &AtomicBool) -> Result<()> {
    let dir = frames_dir(video);
    fs::create_dir(&dir).map_err(|error| Failure::io(&dir, error))?;
    let mut connection = Connection::open(ws_url)?;
    let session = connection.attach(tab)?;
    let params = json!({"format": "jpeg"});
    connection.call("Page.startScreencast", params, Some(&session))?;
    ready();
    let times = save_frames(&mut connection, &session, &dir, stop);
    let ended = SystemTime::now().duration_since(UNIX_EPOCH);
    let list = concat_list(&times, ended.map_or(0.0, |ended| ended.as_secs_f64()));
    fs::write(dir.join(LIST), list).map_err(|error| Failure::io(&dir, error))?;
    encode(video, &dir, times.is_empty())
}

/// Saves each frame as a JPEG and returns when each was taken, in seconds since the epoch.
fn save_frames(
    connection: &mut Connection,
    session: &str,
    dir: &Path,
    stop: &AtomicBool,
) -> Vec<f64> {
    let (started, mut bytes, mut times) = (Instant::now(), 0, Vec::new());
    while !stop.load(Ordering::SeqCst) && started.elapsed() < MAX_RUN && bytes < MAX_BYTES {
        let wanted = |event: &Event| {
            matches!(
                event.method.as_str(),
                "Page.screencastFrame" | "Target.detachedFromTarget"
            )
        };
        let event = match connection.wait_for(wanted, TICK, "a screencast frame") {
            Ok(event) if event.method == "Page.screencastFrame" => event,
            Err(failure) if failure.code == Code::Timeout => continue,
            Ok(_) | Err(_) => break,
        };
        let ack = json!({"sessionId": event.params.get("sessionId")});
        connection
            .send("Page.screencastFrameAck", ack, Some(session))
            .ok();
        if let Some((time, size)) = save(&event, dir, times.len() + 1) {
            times.push(time);
            bytes += size;
        }
    }
    times
}

/// The frame as file number `number`, with when it was taken and how big it is.
fn save(event: &Event, dir: &Path, number: usize) -> Option<(f64, usize)> {
    let time = event.params.pointer("/metadata/timestamp")?.as_f64()?;
    let jpeg = STANDARD.decode(event.params.get("data")?.as_str()?).ok()?;
    fs::write(dir.join(format!("{number:06}.jpg")), &jpeg).ok()?;
    Some((time, jpeg.len()))
}

/// Each frame shown until the next one was taken, so a page that changes in bursts plays back at
/// the pace it had. The last stays until `ended`: ffmpeg learns how long a frame lasts only from
/// the one after it, so the last is listed again to end the video there.
fn concat_list(times: &[f64], ended: f64) -> String {
    let until = times.iter().skip(1).chain([&ended]);
    let mut list = String::new();
    for (number, (time, next)) in (1..).zip(times.iter().zip(until)) {
        let shown = (next - time).max(LEAST_SHOWN);
        let file = format!("{number:06}.jpg");
        writeln!(
            list,
            "file '{file}'\noption framerate 1000\nduration {shown:.6}"
        )
        .ok();
    }
    if !times.is_empty() {
        let repeated = format!("{:06}.jpg", times.len());
        writeln!(list, "file '{repeated}'\noption framerate 1000").ok();
    }
    list
}

/// Makes the video with ffmpeg, honouring the frames' timestamps, and removes the frames. Without
/// ffmpeg, or when it fails, they stay.
fn encode(video: &Path, dir: &Path, empty: bool) -> Result<()> {
    if empty {
        return fs::remove_dir_all(dir).map_err(|error| Failure::io(dir, error));
    }
    let codec: &[&str] = if video
        .extension()
        .is_some_and(|extension| extension == "mp4")
    {
        &["-preset", "veryfast"]
    } else {
        &["-deadline", "realtime", "-cpu-used", "8"]
    };
    let made = Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
        ])
        .arg(dir.join(LIST))
        .args(["-fps_mode", "vfr", "-pix_fmt", "yuv420p"])
        .args(["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"])
        .args(codec)
        .arg(video)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match made {
        Ok(status) if status.success() => {
            fs::remove_dir_all(dir).map_err(|error| Failure::io(dir, error))
        }
        Ok(_) => fs::remove_file(video).map_err(|error| Failure::io(video, error)),
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::concat_list;

    #[test]
    fn each_frame_is_shown_until_the_next_was_taken() {
        let list = concat_list(&[10.0, 10.5, 12.0], 12.25);
        let entry = |number: u32, shown: &str| {
            format!("file '{number:06}.jpg'\noption framerate 1000\n{shown}")
        };
        let expected = [
            entry(1, "duration 0.500000\n"),
            entry(2, "duration 1.500000\n"),
            entry(3, "duration 0.250000\n"),
            entry(3, ""),
        ];
        assert_eq!(list, expected.concat());
        assert!(concat_list(&[10.0, 10.0], 9.0).contains("duration 0.001000"));
    }
}
