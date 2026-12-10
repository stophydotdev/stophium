//! `open --keep`: a keeper, one small background process per session, holds what a long-lived
//! `batch` or `mcp` holds between the session's one-shot commands: the DevTools connection, the
//! dialog guard, the network recorder and the overrides watch. Before a command reads its own
//! command line, it hands its argv to the keeper over a Unix socket in the session's folder and
//! prints what the keeper printed for it, with the same exit code. A command the keeper cannot
//! run as the command itself would, and every command while no keeper answers, runs in-process,
//! as without `--keep`. The keeper exits once its browser does, or after 30 minutes unused.

mod client;
mod keeper;
#[cfg(test)]
mod tests;

use std::env::{self, VarError};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use serde::{Deserialize, Serialize};

use crate::commands::Context;
use crate::session::Store;
pub(crate) use client::client;
pub(crate) use keeper::serve;

/// What a command reads from the environment besides its argv. A keeper runs a command only
/// when each is as the keeper sees it.
const ENV: [&str; 9] = [
    "STOPHIUM_SESSION",
    "STOPHIUM_CONTEXT",
    "STOPHIUM_HOME",
    "STOPHIUM_KEY",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "HOME",
];

/// What a keeper says first: it is ready for a command line; then that it runs the command, or
/// that the command must run in-process.
const READY: u8 = b'+';
const RUNS: u8 = b'R';
const DECLINED: u8 = b'-';

/// A command as a keeper runs it: its argv without the binary, and where and how it was run.
#[derive(Serialize, Deserialize)]
struct Request {
    argv: Vec<String>,
    cwd: PathBuf,
    env: Vec<Option<String>>,
}

/// The values of [`ENV`]; `None` when one is not text.
fn environment() -> Option<Vec<Option<String>>> {
    let value = |name| match env::var(name) {
        Ok(value) => Some(Some(value)),
        Err(VarError::NotPresent) => Some(None),
        Err(VarError::NotUnicode(_)) => None,
    };
    ENV.into_iter().map(value).collect()
}

/// The keeper's socket in the session's folder; `None` when the store's path is relative, as a
/// command elsewhere would find another.
fn socket(store: &Store, session: &str) -> Option<PathBuf> {
    let path = store.folder(session).ok()?.join("keep");
    path.is_absolute().then_some(path)
}

/// A connection to the keeper at `path`, when one listens there as this user.
fn connect(path: &Path) -> Option<UnixStream> {
    UnixStream::connect(path).ok().filter(same_user)
}

/// Whether the process at the other end of `stream` runs as this user. Only Linux tells, so
/// elsewhere no keeper starts and every command runs in-process.
#[cfg(target_os = "linux")]
fn same_user(stream: &UnixStream) -> bool {
    let peer = rustix::net::sockopt::socket_peercred(stream);
    peer.is_ok_and(|peer| peer.uid == rustix::process::getuid())
}

#[cfg(not(target_os = "linux"))]
fn same_user(_: &UnixStream) -> bool {
    false
}

/// Starts the session's keeper unless one runs, and waits until it listens. Without a keeper
/// each command runs in-process, so one that cannot start is no failure.
pub(crate) fn start(context: &Context) {
    let Some(path) = socket(&context.store, &context.session) else {
        return;
    };
    if !cfg!(target_os = "linux") || connect(&path).is_some() {
        return;
    }
    let Ok(exe) = env::current_exe() else {
        return;
    };
    let child = Command::new(exe)
        .args(["keep", "--session", &context.session])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return;
    };
    if let Some(stdout) = child.stdout.take() {
        BufReader::new(stdout).read_line(&mut String::new()).ok();
    }
    thread::spawn(move || child.wait());
}
