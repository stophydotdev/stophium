//! `record` and `trace`: a video of the tab and a performance trace of the browser, to see what
//! happened when a run failed.
//!
//! Nothing holds a connection between commands, so `start` runs a hidden copy of this binary, a
//! recorder, with a DevTools connection of its own. A recorder writes until SIGTERM, which `stop`
//! and `session close` send, or until the browser goes away or [`MAX_RUN`] passes. It finishes
//! its file before it exits, so none outlives its browser.

mod process;
mod screencast;
mod trace;

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use clap::Subcommand;
use serde_json::json;

use crate::commands::{self, Context, Output};
use crate::failure::{Code, Failure, Result};
pub(crate) use process::end_all;
use process::{Kind, absolute, finish, io_failure, ready, recorder_command, start};

/// How long a recorder runs before it finishes by itself.
const MAX_RUN: Duration = Duration::from_mins(30);

/// How much a recorder writes before it finishes by itself.
const MAX_BYTES: usize = 2 << 30;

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
        RecordingCommand::Record {
            action: RecordAction::Stop,
        } => stop_video(context),
        RecordingCommand::Trace {
            action: TraceAction::Start { categories },
        } => start_trace(context, categories.as_deref()),
        RecordingCommand::Trace {
            action: TraceAction::Stop { path },
        } => stop_trace(context, &path),
    }
}

/// Runs a recorder until it is told to stop, as the hidden commands `start` runs.
pub(crate) fn recorder(job: &Recorder, stop: &AtomicBool) -> std::result::Result<(), String> {
    match job {
        Recorder::RecordHelper { ws_url, tab, path } => screencast::run(ws_url, tab, path, stop),
        Recorder::TraceHelper {
            ws_url,
            path,
            categories,
        } => trace::run(ws_url, path, categories.as_deref(), stop),
    }
    .map_err(|failure| failure.message)
}

fn start_video(context: &Context, path: &Path) -> Result<Output> {
    if !matches!(
        path.extension().and_then(OsStr::to_str),
        Some("webm" | "mp4")
    ) {
        return Err(Failure::new(
            Code::Usage,
            "record takes a path that ends in .webm or .mp4",
        ));
    }
    let (record, _, tab) = commands::current(context)?;
    let path = absolute(path)?;
    let mut recorder = recorder_command(Kind::Video)?;
    recorder
        .args(["--ws-url", &record.ws_url, "--tab", &tab.id])
        .arg("--path")
        .arg(&path);
    let pid = start(context, Kind::Video, recorder, &path)?;
    Ok(Output {
        text: format!(
            "recording tab {} to {} (pid {pid})",
            tab.short_id(),
            path.display()
        ),
        json: json!({"tab": tab.short_id(), "path": path, "pid": pid}),
    })
}

fn start_trace(context: &Context, categories: Option<&str>) -> Result<Output> {
    let (record, _) = commands::running(context)?;
    let staged = absolute(&context.store.beside(&context.session, "tracing")?)?;
    fs::remove_file(&staged).ok();
    let mut recorder = recorder_command(Kind::Trace)?;
    recorder
        .args(["--ws-url", &record.ws_url])
        .arg("--path")
        .arg(&staged);
    if let Some(categories) = categories {
        recorder.arg(format!("--categories={categories}"));
    }
    let pid = start(context, Kind::Trace, recorder, &staged)?;
    Ok(Output {
        text: format!("tracing the browser (pid {pid})"),
        json: json!({"pid": pid}),
    })
}

fn stop_video(context: &Context) -> Result<Output> {
    let path = finish(context, Kind::Video)?;
    if let Ok(saved) = fs::metadata(&path) {
        return Ok(Output {
            text: format!("{} ({} bytes)", path.display(), saved.len()),
            json: json!({"path": path, "bytes": saved.len()}),
        });
    }
    let frames = screencast::frames_dir(&path);
    if !frames.is_dir() {
        return Err(Failure::new(Code::Io, "the recording saved nothing"));
    }
    let list = frames.join(screencast::LIST);
    Ok(Output {
        text: format!(
            "ffmpeg did not make the video, so its frames and their timestamps are in {}\n\
             to make it: ffmpeg -f concat -safe 0 -i {} -fps_mode vfr {}",
            frames.display(),
            list.display(),
            path.display()
        ),
        json: json!({"frames": frames, "list": list}),
    })
}

fn stop_trace(context: &Context, path: &Path) -> Result<Output> {
    let staged = finish(context, Kind::Trace)?;
    let bytes = fs::copy(&staged, path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            Failure::new(
                Code::Connection,
                "the browser went away before the trace ended, so none was saved",
            )
        } else {
            io_failure(path)(error)
        }
    })?;
    fs::remove_file(&staged).ok();
    Ok(Output {
        text: format!("{} ({bytes} bytes)", path.display()),
        json: json!({"path": path, "bytes": bytes}),
    })
}
