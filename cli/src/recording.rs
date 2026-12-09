//! `record` and `trace`: a video of the tab and a performance trace of the browser, to see what
//! happened when a run failed.
//!
//! Nothing holds a connection between commands, so `start` runs a hidden copy of this binary, a
//! recorder, with a DevTools connection of its own. A recorder writes until SIGTERM, which `stop`
//! and `session close` send, or until the browser goes away or [`helper::MAX_RUN`] passes. It
//! finishes its file before it exits, so none outlives its browser. `start` keeps its pid and
//! the file it writes beside the session's record; a trace's file is the session's own, which
//! `trace stop` copies to the path it is given.

mod helper;

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use clap::Subcommand;
use rustix::process::{Pid, Signal, kill_process};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::commands::{self, Context, Output};
use crate::failure::{Code, Failure, Result};
use crate::launch;
use crate::poll;
use crate::session::Store;
pub(crate) use helper::{Recorder, recorder};

/// How long `stop` waits for a recorder to write its file, which includes encoding a video.
const FINISH_WAIT: Duration = Duration::from_secs(120);

/// Commands that record the session.
#[derive(Subcommand)]
pub(crate) enum RecordingCommand {
    /// Record the tab as a video: `record start`, then `record stop`.
    Record {
        #[command(subcommand)]
        action: RecordAction,
    },
    /// Trace the browser's performance and network for Chrome's Performance panel or Perfetto:
    /// `trace start`, then `trace stop`.
    Trace {
        #[command(subcommand)]
        action: TraceAction,
    },
}

#[derive(Subcommand)]
pub(crate) enum RecordAction {
    /// Start recording the tab, in the background, to a .webm or .mp4 file.
    Start {
        #[arg(default_value = "recording.webm")]
        path: PathBuf,
    },
    /// Finish the recording and print where it is saved.
    Stop,
}

#[derive(Subcommand)]
pub(crate) enum TraceAction {
    /// Start tracing the whole browser, in the background.
    Start {
        /// Trace categories, comma separated, instead of the ones the Performance panel reads.
        #[arg(long, allow_hyphen_values = true)]
        categories: Option<String>,
    },
    /// Finish the trace and save it as JSON.
    Stop {
        #[arg(default_value = "trace.json")]
        path: PathBuf,
    },
}

/// The two recorders, by the command that runs each.
const KINDS: [&str; 2] = ["record", "trace"];

/// A recorder `start` ran: its pid, and the file it writes.
#[derive(Serialize, Deserialize)]
struct Running {
    pid: i32,
    path: PathBuf,
}

impl RecordingCommand {
    /// The file the command writes, which must stay inside the working directory unless the
    /// session allows `files`.
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::Record {
                action: RecordAction::Start { path },
            }
            | Self::Trace {
                action: TraceAction::Stop { path },
            } => Some(path),
            Self::Record {
                action: RecordAction::Stop,
            }
            | Self::Trace {
                action: TraceAction::Start { .. },
            } => None,
        }
    }
}

pub(crate) fn run(context: &Context, command: RecordingCommand) -> Result<Output> {
    match command {
        RecordingCommand::Record {
            action: RecordAction::Start { path },
        } => start_video(context, &path),
        RecordingCommand::Trace {
            action: TraceAction::Start { categories },
        } => start_trace(context, categories),
        RecordingCommand::Record {
            action: RecordAction::Stop,
        } => stop_video(context),
        RecordingCommand::Trace {
            action: TraceAction::Stop { path },
        } => stop_trace(context, &path),
    }
}

fn start_video(context: &Context, path: &Path) -> Result<Output> {
    let extension = path.extension().and_then(OsStr::to_str);
    if !matches!(extension, Some("webm" | "mp4")) {
        let message = "record takes a path that ends in .webm or .mp4";
        return Err(Failure::new(Code::Usage, message));
    }
    let (record, _, tab) = commands::current(context)?;
    let path = std::path::absolute(path).map_err(|error| Failure::io(path, error))?;
    let words = ["--ws-url", &record.ws_url, "--tab", &tab.id];
    let pid = start(context, "record", &words, &path)?;
    let (tab, shown) = (tab.short_id(), path.display());
    let text = format!("recording tab {tab} to {shown} (pid {pid})");
    let json = json!({"tab": tab, "path": path, "pid": pid});
    Ok(Output { text, json })
}

fn start_trace(context: &Context, categories: Option<String>) -> Result<Output> {
    let (record, _) = commands::running(context)?;
    let staged = context.store.beside(&context.session, "tracing")?;
    let staged = std::path::absolute(&staged).map_err(|error| Failure::io(&staged, error))?;
    fs::remove_file(&staged).ok();
    let categories = categories.map(|categories| format!("--categories={categories}"));
    let mut words = vec!["--ws-url", &record.ws_url];
    words.extend(categories.as_deref());
    let pid = start(context, "trace", &words, &staged)?;
    let (text, json) = (
        format!("tracing the browser (pid {pid})"),
        json!({"pid": pid}),
    );
    Ok(Output { text, json })
}

fn stop_video(context: &Context) -> Result<Output> {
    let path = finish(context, "record")?;
    if let Ok(saved) = fs::metadata(&path) {
        let text = format!("{} ({} bytes)", path.display(), saved.len());
        let json = json!({"path": path, "bytes": saved.len()});
        return Ok(Output { text, json });
    }
    let frames = helper::frames(&path);
    if !frames.is_dir() {
        return Err(Failure::new(Code::Io, "the recording saved nothing"));
    }
    let list = frames.join(helper::LIST);
    let (shown, listed, video) = (frames.display(), list.display(), path.display());
    let text = format!(
        "ffmpeg did not make the video, so its frames and their timestamps are in {shown}\n\
         to make it: ffmpeg -f concat -safe 0 -i {listed} -fps_mode vfr {video}"
    );
    let json = json!({"frames": frames, "list": list});
    Ok(Output { text, json })
}

fn stop_trace(context: &Context, path: &Path) -> Result<Output> {
    let staged = finish(context, "trace")?;
    let bytes = fs::copy(&staged, path).map_err(|error| {
        if error.kind() != ErrorKind::NotFound {
            return Failure::io(path, error);
        }
        let gone = "the browser went away before the trace ended, so none was saved";
        Failure::new(Code::Connection, gone)
    })?;
    fs::remove_file(&staged).ok();
    let text = format!("{} ({bytes} bytes)", path.display());
    let json = json!({"path": path, "bytes": bytes});
    Ok(Output { text, json })
}

/// Ends the session's recorders before its browser goes, so a trace can still be read. What
/// they wrote stays for `record stop` and `trace stop` to report.
pub(crate) fn end_all(store: &Store, session: &str) {
    for kind in KINDS {
        if let Ok(Some(running)) = load(store, session, kind) {
            end(&running, kind).ok();
        }
    }
}

fn load(store: &Store, session: &str, kind: &str) -> Result<Option<Running>> {
    let text = fs::read_to_string(store.beside(session, kind)?).ok();
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

/// Whether the process is still the recorder of `kind`: a pid alone may have passed to another
/// process since.
fn alive(running: &Running, kind: &str) -> bool {
    let helper = format!("{kind}-helper").into_bytes();
    let words = fs::read(format!("/proc/{}/cmdline", running.pid)).unwrap_or_default();
    words.split(|byte| *byte == 0).any(|word| word == helper)
        && Pid::from_raw(running.pid).is_some_and(launch::alive)
}

/// Tells the recorder to finish and waits until it has exited.
fn end(running: &Running, kind: &str) -> Result<()> {
    if let Some(pid) = Pid::from_raw(running.pid).filter(|_| alive(running, kind)) {
        kill_process(pid, Signal::TERM).ok();
    }
    let what = format!("the {kind} is still being written");
    let gone = || Ok((!alive(running, kind)).then_some(()));
    poll::wait(FINISH_WAIT, Duration::from_millis(20), &what, gone)
}

/// Ends the session's recorder of `kind`, forgets it and returns the file it wrote.
fn finish(context: &Context, kind: &str) -> Result<PathBuf> {
    let Some(running) = load(&context.store, &context.session, kind)? else {
        let message = format!("this session is not running a {kind}");
        return Err(Failure::new(Code::NotRecording, message));
    };
    end(&running, kind)?;
    fs::remove_file(context.store.beside(&context.session, kind)?).ok();
    Ok(running.path)
}

/// Runs this binary as the recorder of `kind`, with `words` and the `path` it writes, waits
/// until it says it is recording, and keeps its pid. A recorder that fails to start prints why
/// on stderr and exits.
fn start(context: &Context, kind: &str, words: &[&str], path: &Path) -> Result<i32> {
    let running = load(&context.store, &context.session, kind)?;
    if running.is_some_and(|running| alive(&running, kind)) {
        let message = format!("this session is already recording: `stophium {kind} stop` first");
        return Err(Failure::new(Code::Usage, message));
    }
    let launch = |error: String| Failure::new(Code::Launch, error);
    let exe = std::env::current_exe().map_err(|error| launch(error.to_string()))?;
    let mut child = Command::new(exe)
        .arg(format!("{kind}-helper"))
        .args(words)
        .arg("--path")
        .arg(path)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| launch(error.to_string()))?;
    let mut answer = String::new();
    if let Some(stdout) = child.stdout.take() {
        BufReader::new(stdout).read_line(&mut answer).ok();
    }
    if answer.trim() != "ready" {
        let mut why = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            stderr.read_to_string(&mut why).ok();
        }
        child.wait().ok();
        let why = why.trim().trim_start_matches("stophium: ");
        return Err(Failure::new(Code::Protocol, why));
    }
    let pid = i32::try_from(child.id()).map_err(|error| launch(format!("pid: {error}")))?;
    let (file, path) = (
        context.store.beside(&context.session, kind)?,
        path.to_owned(),
    );
    let text = serde_json::to_string(&Running { pid, path });
    let text = text.map_err(|error| Failure::io(&file, error))?;
    fs::write(&file, text).map_err(|error| Failure::io(&file, error))?;
    Ok(pid)
}
