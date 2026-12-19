//! Tracing belongs to the DevTools connection that started it, which is why a recorder holds
//! one.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::cdp::{Connection, Event, field};
use crate::failure::{Code, Failure, Result};

/// The recorders `start` runs. Nothing else starts them.
#[derive(Subcommand)]
pub(crate) enum Recorder {
    #[command(hide = true)]
    RecordHelper {
        #[arg(long)]
        ws_url: String,
        #[arg(long)]
        tab: String,
        #[arg(long)]
        path: PathBuf,
    },
    #[command(hide = true)]
    TraceHelper {
        #[arg(long)]
        ws_url: String,
        #[arg(long)]
        path: PathBuf,
        #[arg(long, allow_hyphen_values = true)]
        categories: Option<String>,
    },
}

pub(crate) fn recorder(job: &Recorder, stop: &AtomicBool) -> std::result::Result<(), String> {
    match job {
        Recorder::RecordHelper { ws_url, tab, path } => video(ws_url, tab, path, stop),
        Recorder::TraceHelper {
            ws_url,
            path,
            categories,
        } => trace(ws_url, path, categories.as_deref(), stop),
    }
    .map_err(|failure| failure.message)
}

pub(super) const MAX_RUN: Duration = Duration::from_mins(30);

const MAX_BYTES: usize = 2 << 30;

const TICK: Duration = Duration::from_millis(250);

const LEAST_SHOWN: f64 = 0.001;

/// The frames' list, in ffmpeg's concat format: each frame's file and how long it is shown. The
/// `framerate` option gives each image the millisecond clock concat keeps time in, which is
/// otherwise 25 frames a second.
pub(super) const LIST: &str = "frames.ffconcat";

/// What Chrome's Performance panel records: the main thread, frames, network and user timings.
const CATEGORIES: &str = "devtools.timeline,disabled-by-default-devtools.timeline,\
    disabled-by-default-devtools.timeline.frame,v8.execute,toplevel,blink.user_timing,loading,\
    latencyInfo";

const END_WAIT: Duration = Duration::from_secs(60);

const CHUNK: u32 = 1 << 20;

pub(super) fn frames(video: &Path) -> PathBuf {
    video.with_extension("frames")
}

pub(super) fn video(ws_url: &str, tab: &str, video: &Path, stop: &AtomicBool) -> Result<()> {
    let dir = frames(video);
    fs::create_dir(&dir).map_err(|error| Failure::io(&dir, error))?;
    let mut connection = Connection::open(ws_url)?;
    let session = connection.attach(tab)?;
    let jpeg = json!({"format": "jpeg"});
    connection.call("Page.startScreencast", jpeg, Some(&session))?;
    let (mut times, mut bytes) = (Vec::new(), 0);
    let wanted = ["Page.screencastFrame", "Target.detachedFromTarget"];
    let wanted = |event: &Event| wanted.contains(&event.method.as_str());
    let frame = |link: &mut Connection, event: &Event| {
        if event.method != "Page.screencastFrame" {
            return false;
        }
        let ack = json!({"sessionId": event.params.get("sessionId")});
        link.send("Page.screencastFrameAck", ack, Some(&session))
            .ok();
        if let Some((time, size)) = save(&event.params, &dir, times.len() + 1) {
            times.push(time);
            bytes += size;
        }
        bytes < MAX_BYTES
    };
    record(&mut connection, stop, wanted, frame).ok();
    let ended = SystemTime::now().duration_since(UNIX_EPOCH);
    let list = concat_list(&times, ended.map_or(0.0, |ended| ended.as_secs_f64()));
    fs::write(dir.join(LIST), list).map_err(|error| Failure::io(&dir, error))?;
    encode(video, &dir, times.is_empty())
}

/// A browser that goes away takes its trace with it.
pub(super) fn trace(
    ws_url: &str,
    path: &Path,
    categories: Option<&str>,
    stop: &AtomicBool,
) -> Result<()> {
    let mut connection = Connection::open(ws_url)?;
    let categories: Vec<&str> = categories.unwrap_or(CATEGORIES).split(',').collect();
    let config = json!({"recordMode": "recordContinuously", "includedCategories": categories});
    let params = json!({"transferMode": "ReturnAsStream", "traceConfig": config});
    connection.call("Tracing.start", params, None)?;
    record(&mut connection, stop, |_| false, |_, _| true)?;
    connection.call("Tracing.end", json!({}), None)?;
    let complete = |event: &Event| event.method == "Tracing.tracingComplete";
    let done = connection.wait_for(complete, END_WAIT, "the trace to complete")?;
    let handle = field(&done.params, "/stream", "Tracing.tracingComplete")?;
    let mut file = BufWriter::new(File::create(path).map_err(|error| Failure::io(path, error))?);
    loop {
        let read = json!({"handle": handle, "size": CHUNK});
        let chunk = connection.call("IO.read", read, None)?;
        file.write_all(field(&chunk, "/data", "IO.read")?.as_bytes())
            .map_err(|error| Failure::io(path, error))?;
        if chunk.get("eof") != Some(&Value::Bool(false)) {
            break;
        }
    }
    file.flush().map_err(|error| Failure::io(path, error))?;
    let close = json!({"handle": handle});
    connection.call("IO.close", close, None).ok();
    Ok(())
}

fn record(
    connection: &mut Connection,
    stop: &AtomicBool,
    wanted: impl Fn(&Event) -> bool,
    mut each: impl FnMut(&mut Connection, &Event) -> bool,
) -> Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "ready").and_then(|()| stdout.flush()).ok();
    let started = Instant::now();
    while !stop.load(Ordering::SeqCst) && started.elapsed() < MAX_RUN {
        match connection.wait_for(&wanted, TICK, "the end of the recording") {
            Ok(event) if !each(connection, &event) => break,
            Err(failure) if failure.code != Code::Timeout => return Err(failure),
            Ok(_) | Err(_) => {}
        }
    }
    Ok(())
}

fn save(frame: &Value, dir: &Path, number: usize) -> Option<(f64, usize)> {
    let time = frame.pointer("/metadata/timestamp")?.as_f64()?;
    let jpeg = STANDARD.decode(frame.get("data")?.as_str()?).ok()?;
    fs::write(dir.join(format!("{number:06}.jpg")), &jpeg).ok()?;
    Some((time, jpeg.len()))
}

/// ffmpeg learns how long a frame lasts only from the one after it, so the last is listed again
/// to end the video at `ended`.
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

fn encode(video: &Path, dir: &Path, empty: bool) -> Result<()> {
    if empty {
        return fs::remove_dir_all(dir).map_err(|error| Failure::io(dir, error));
    }
    let codec: &[&str] = match video.extension().and_then(OsStr::to_str) {
        Some("mp4") => &["-preset", "veryfast"],
        _ => &["-deadline", "realtime", "-cpu-used", "8"],
    };
    let made = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error"])
        .args(["-f", "concat", "-safe", "0", "-i"])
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
        let entry = |number: u32, shown: &str| {
            format!("file '{number:06}.jpg'\noption framerate 1000\n{shown}")
        };
        let expected = [
            entry(1, "duration 0.500000\n"),
            entry(2, "duration 1.500000\n"),
            entry(3, "duration 0.250000\n"),
            entry(3, ""),
        ];
        assert_eq!(concat_list(&[10.0, 10.5, 12.0], 12.25), expected.concat());
        assert!(concat_list(&[10.0, 10.0], 9.0).contains("duration 0.001000"));
    }
}
