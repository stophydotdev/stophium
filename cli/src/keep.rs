//! `open --keep`: a keeper, one small background process per session, holds what a long-lived
//! `batch` or `mcp` holds between the session's one-shot commands: the DevTools connection, the
//! dialog guard, the network recorder and the overrides watch. Before a command reads its own
//! command line, it asks the keeper over a Unix socket in the session's folder to run it, and
//! prints what the keeper printed for it, with the same exit code. The keeper serves one
//! command at a time; the others wait their turn. A command the keeper cannot run as the
//! command itself would gets the session to itself instead: the keeper lets go of what it
//! holds and waits until that command's process ends. Only a command that finds no keeper,
//! and `close` of the whole browser, runs without asking. The keeper exits once its browser
//! does, or after 30 minutes unused.
//! Linux only: the keeper and its commands check each other's user with `SO_PEERCRED`.

mod client;
mod keeper;
#[cfg(test)]
mod tests;

use std::env::{self, VarError};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::Mode;
use rustix::io::Errno;
use rustix::net::sockopt::{Timeout, set_socket_timeout};
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
use rustix::process::umask;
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

/// How long a command waits for a keeper to take its connection, and a starting keeper for the
/// session's lock or for the keeper that holds it to take one. A keeper takes each connection
/// at once, also while it runs a command, so one that does not is stopped.
const WAIT: Duration = Duration::from_secs(5);
/// What a keeper says as it takes a connection.
const ACCEPTED: u8 = b'+';
/// What a keeper says to [`Ask::Yield`]: it let go of what it holds and takes no other
/// command until this connection closes.
const YIELDED: u8 = b'-';

/// What a command asks of its session's keeper, in one JSON line.
#[derive(Serialize, Deserialize)]
enum Ask {
    /// Run this command and reply with what it printed, or yield when it cannot.
    Run(Request),
    /// Let the command run in its own process.
    Yield,
}

/// A command as a keeper runs it: its argv without the binary, and where and how it was run.
#[derive(Serialize, Deserialize)]
struct Request {
    argv: Vec<String>,
    cwd: PathBuf,
    env: Vec<Option<String>>,
    umask: u32,
}

impl Request {
    /// `argv` as this process would run it; `None` when its working directory or a variable of
    /// [`ENV`] cannot be read.
    fn here(argv: Vec<String>) -> Option<Self> {
        Some(Self {
            argv,
            cwd: env::current_dir().ok()?,
            env: environment()?,
            umask: mask(),
        })
    }
}

/// `request` as the line that asks a keeper to run it; one that asks it to yield without a
/// request, or for one that is not text.
fn line(request: Option<Request>) -> Vec<u8> {
    let run = request.and_then(|request| serde_json::to_vec(&Ask::Run(request)).ok());
    let mut line = run.unwrap_or_else(|| serde_json::to_vec(&Ask::Yield).unwrap_or_default());
    line.push(b'\n');
    line
}

/// The process's file mode mask.
fn mask() -> u32 {
    let mask = umask(Mode::empty());
    umask(mask);
    mask.as_raw_mode()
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

/// A connection the keeper at `path` took, within [`WAIT`]; `None` when no keeper of this
/// user's listens there, or one that is ending closed it without taking it.
fn connect(path: &Path) -> io::Result<Option<UnixStream>> {
    let started = Instant::now();
    let flags = SocketFlags::CLOEXEC;
    let socket = rustix::net::socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
    set_socket_timeout(&socket, Timeout::Send, Some(WAIT))?;
    match rustix::net::connect(&socket, &SocketAddrUnix::new(path)?) {
        Err(Errno::NOENT | Errno::CONNREFUSED) => return Ok(None),
        connected => connected?,
    }
    let stream = UnixStream::from(socket);
    if !same_user(&stream) {
        return Ok(None);
    }
    let left = WAIT.saturating_sub(started.elapsed());
    stream.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
    let mut said = [0];
    match (&stream).read(&mut said) {
        Ok(1) if said == [ACCEPTED] => {}
        Ok(0) => return Ok(None),
        Err(error) if error.kind() == ErrorKind::ConnectionReset => return Ok(None),
        Ok(_) => return Err(ErrorKind::InvalidData.into()),
        Err(error) => return Err(error),
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    Ok(Some(stream))
}

/// Whether the process at the other end of `stream` runs as this user.
fn same_user(stream: &UnixStream) -> bool {
    let peer = rustix::net::sockopt::socket_peercred(stream);
    peer.is_ok_and(|peer| peer.uid == rustix::process::getuid())
}

/// Starts the session's keeper unless one runs, and waits until one takes commands. Without a
/// keeper each command runs in-process, so one that cannot start is no failure.
pub(crate) fn start(context: &Context) {
    let Some(path) = socket(&context.store, &context.session) else {
        return;
    };
    if matches!(connect(&path), Ok(Some(_))) {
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
