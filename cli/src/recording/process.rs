//! The recorder as a process: running it, finding it again by the file `start` keeps beside the
//! session's record, and ending it.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use serde::{Deserialize, Serialize};

use crate::commands::Context;
use crate::failure::{Code, Failure, Result};
use crate::launch;
use crate::session::Store;

/// How long `stop` waits for a recorder to write its file, which includes encoding a video.
const FINISH_WAIT: Duration = Duration::from_secs(120);

const POLL: Duration = Duration::from_millis(20);

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Video,
    Trace,
}

const KINDS: [Kind; 2] = [Kind::Video, Kind::Trace];

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Video => "record",
            Self::Trace => "trace",
        }
    }

    fn recorder(self) -> &'static str {
        match self {
            Self::Video => "record-helper",
            Self::Trace => "trace-helper",
        }
    }
}

/// A recorder `start` ran, as its file beside the session's record says: its pid, and the file
/// it writes. A trace's file is the session's own, which `trace stop` copies to the path it is
/// given.
#[derive(Serialize, Deserialize)]
struct Running {
    pid: i32,
    path: PathBuf,
}

impl Running {
    fn load(store: &Store, session: &str, kind: Kind) -> Result<Option<Self>> {
        let file = store.beside(session, kind.name())?;
        Ok(fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok()))
    }

    /// Whether the process is still the recorder: a pid alone may have passed to another process
    /// since.
    fn alive(&self, kind: Kind) -> bool {
        let named = fs::read(format!("/proc/{}/cmdline", self.pid)).is_ok_and(|command| {
            let mut words = command.split(|byte| *byte == 0);
            words.any(|word| word == kind.recorder().as_bytes())
        });
        named && Pid::from_raw(self.pid).is_some_and(launch::alive)
    }

    /// Tells the recorder to finish and waits until it has exited.
    fn end(&self, kind: Kind) -> Result<()> {
        if let Some(pid) = Pid::from_raw(self.pid).filter(|_| self.alive(kind)) {
            kill_process(pid, Signal::TERM).ok();
        }
        let deadline = Instant::now() + FINISH_WAIT;
        while self.alive(kind) && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        if self.alive(kind) {
            return Err(Failure::maybe_ran(
                Code::Timeout,
                format!("the {} is still being written", kind.name()),
            ));
        }
        Ok(())
    }
}

/// Ends the session's recorders before its browser goes, so a trace can still be read. What
/// they wrote stays for `record stop` and `trace stop` to report.
pub(crate) fn end_all(store: &Store, session: &str) {
    for kind in KINDS {
        if let Ok(Some(running)) = Running::load(store, session, kind) {
            running.end(kind).ok();
        }
    }
}

/// Ends the session's recorder of `kind`, forgets it and returns the file it wrote.
pub(super) fn finish(context: &Context, kind: Kind) -> Result<PathBuf> {
    let Some(running) = Running::load(&context.store, &context.session, kind)? else {
        return Err(Failure::new(
            Code::NotRecording,
            format!("this session is not running a {}", kind.name()),
        ));
    };
    running.end(kind)?;
    fs::remove_file(context.store.beside(&context.session, kind.name())?).ok();
    Ok(running.path)
}

pub(super) fn recorder_command(kind: Kind) -> Result<Command> {
    let exe =
        std::env::current_exe().map_err(|error| Failure::new(Code::Launch, error.to_string()))?;
    let mut command = Command::new(exe);
    command.arg(kind.recorder());
    Ok(command)
}

/// Runs the recorder, waits until it says it is recording, and keeps its pid. A recorder that
/// fails to start prints why on stderr and exits.
pub(super) fn start(
    context: &Context,
    kind: Kind,
    mut recorder: Command,
    saves_to: &Path,
) -> Result<i32> {
    let running = Running::load(&context.store, &context.session, kind)?;
    if running.is_some_and(|running| running.alive(kind)) {
        return Err(Failure::new(
            Code::Usage,
            format!(
                "this session is already recording: `stophium {} stop` first",
                kind.name()
            ),
        ));
    }
    let mut child = recorder
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Failure::new(Code::Launch, error.to_string()))?;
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
    let pid = i32::try_from(child.id())
        .map_err(|error| Failure::new(Code::Launch, format!("pid: {error}")))?;
    let file = context.store.beside(&context.session, kind.name())?;
    let text = serde_json::to_string(&Running {
        pid,
        path: saves_to.to_owned(),
    })
    .map_err(io_failure(&file))?;
    fs::write(&file, text).map_err(io_failure(&file))?;
    Ok(pid)
}

/// What a recorder prints once it records, which `start` waits for.
pub(super) fn ready() {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "ready").and_then(|()| stdout.flush()).ok();
}

pub(super) fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).map_err(io_failure(path))
}

pub(super) fn io_failure<E: std::fmt::Display>(path: &Path) -> impl Fn(E) -> Failure {
    let path = path.to_owned();
    move |error| Failure::new(Code::Io, format!("{}: {error}", path.display()))
}
