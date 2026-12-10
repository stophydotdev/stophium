//! The keeper's side: listen on the session's socket and run each command it is handed as the
//! command line would, beside what [`Held`] keeps.

use std::env;
use std::fs::{self, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::iter;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use clap::{CommandFactory, FromArgMatches};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::Pid;

use super::{DECLINED, READY, RUNS, Request, environment, same_user, socket};
use crate::commands::Context;
use crate::dispatch::SessionCommand;
use crate::held::Held;
use crate::session::Store;
use crate::{Cli, Commands, Globals, allow, cookies, launch};

/// How long a keeper waits for its next command before it exits.
const IDLE: Duration = Duration::from_mins(30);
/// How long a keeper waits for a command line once it said it is ready.
const SEND: Duration = Duration::from_secs(1);

/// `stophium keep`: serves the session's commands on its socket, saying `ready` on stdout once
/// it listens, until the session's browser exits or [`IDLE`] passes without a command.
pub(crate) fn serve(store: &Store, session: &str) -> Result<(), String> {
    let record = store.load(session).map_err(|failure| failure.to_string())?;
    let pid = record.and_then(|record| Pid::from_raw(record.pid));
    let pid = pid.ok_or_else(|| format!("session `{session}` is not running"))?;
    let path = socket(store, session).ok_or("the session's folder is a relative path")?;
    let bound = listen(&path).map_err(|error| format!("{}: {error}", path.display()));
    let (listener, inode) = bound?;
    writeln!(io::stdout().lock(), "ready").map_err(|error| format!("stdout: {error}"))?;
    let mut keeper = Keeper {
        store: store.clone(),
        session: session.to_owned(),
        held: Rc::default(),
        tree: Cli::command(),
        env: environment(),
    };
    let exited = pidfd(pid);
    while waiting(&listener, exited.as_ref(), pid) {
        if let Ok((stream, _)) = listener.accept() {
            keeper.answer(stream).ok();
        }
    }
    if fs::metadata(&path).is_ok_and(|now| now.ino() == inode) {
        fs::remove_file(&path).ok();
    }
    Ok(())
}

/// Listens on `path`, in a folder only this user can open, unless a keeper listens there
/// already. Returns the socket's inode too, so the keeper removes only its own.
fn listen(path: &Path) -> io::Result<(UnixListener, u64)> {
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder)?;
    fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    if UnixStream::connect(path).is_ok() {
        return Err(io::Error::new(ErrorKind::AddrInUse, "a keeper runs"));
    }
    if let Err(error) = fs::remove_file(path)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(error);
    }
    let listener = UnixListener::bind(path)?;
    Ok((listener, fs::metadata(path)?.ino()))
}

/// Waits for a connection on `listener`: `false` once the browser `pid` exited or [`IDLE`]
/// passed. Linux wakes on the browser's pidfd; elsewhere it looks every second.
fn waiting(listener: &UnixListener, exited: Option<&OwnedFd>, pid: Pid) -> bool {
    let idle = Instant::now() + IDLE;
    let every = if exited.is_some() {
        IDLE
    } else {
        Duration::from_secs(1)
    };
    loop {
        let mut fds: Vec<_> = iter::once(PollFd::new(listener, PollFlags::IN))
            .chain(exited.map(|exited| PollFd::new(exited, PollFlags::IN)))
            .collect();
        let left = idle.saturating_duration_since(Instant::now());
        let timeout = Timespec::try_from(every.min(left)).ok();
        let woke = poll(&mut fds, timeout.as_ref()).is_ok_and(|ready| ready > 0);
        if !launch::alive(pid) || Instant::now() >= idle {
            return false;
        }
        let called = fds.first().map(PollFd::revents);
        if woke && called.is_some_and(|events| events.contains(PollFlags::IN)) {
            return true;
        }
    }
}

#[cfg(target_os = "linux")]
fn pidfd(pid: Pid) -> Option<OwnedFd> {
    rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()).ok()
}

#[cfg(not(target_os = "linux"))]
fn pidfd(_: Pid) -> Option<OwnedFd> {
    None
}

/// What a keeper holds for its commands, and the tree it reads them with, built once.
struct Keeper {
    store: Store,
    session: String,
    held: Rc<Held>,
    tree: clap::Command,
    /// [`super::ENV`] as the keeper sees it.
    env: Option<Vec<Option<String>>>,
}

impl Keeper {
    /// Answers one connection from this user: ready, then whether it runs the command, then
    /// the command's reply.
    fn answer(&mut self, mut stream: UnixStream) -> io::Result<()> {
        if !same_user(&stream) {
            return Ok(());
        }
        stream.write_all(&[READY])?;
        stream.set_read_timeout(Some(SEND))?;
        let mut request = Vec::new();
        stream.read_to_end(&mut request)?;
        let Some((command, globals)) = self.take(&request) else {
            return stream.write_all(&[DECLINED]);
        };
        stream.write_all(&[RUNS])?;
        let held = Some(Rc::clone(&self.held));
        stream.write_all(&reply(&self.store, command, globals, held))
    }

    /// The command `request` asks for, when it runs here as it would in-process: in the
    /// keeper's session and environment, and not one [`kept`] leaves out.
    fn take(&mut self, request: &[u8]) -> Option<(SessionCommand, Globals)> {
        let request: Request = serde_json::from_slice(request).ok()?;
        if self.env.as_ref() != Some(&request.env) {
            return None;
        }
        env::set_current_dir(&request.cwd).ok()?;
        let args = iter::once("stophium".to_owned()).chain(request.argv);
        let mut matches = self.tree.try_get_matches_from_mut(args).ok()?;
        let Cli {
            command: Commands::Session(command),
            globals,
        } = Cli::from_arg_matches_mut(&mut matches).ok()?
        else {
            return None;
        };
        (globals.session == self.session && kept(&command)).then_some((command, globals))
    }
}

/// Runs `command` as `main` does, beside what `held` keeps, and returns what it printed: the
/// exit code, the length of stdout, stdout, then stderr.
pub(super) fn reply(
    store: &Store,
    command: SessionCommand,
    globals: Globals,
    held: Option<Rc<Held>>,
) -> Vec<u8> {
    let Globals {
        session,
        context: within,
        tab,
        json,
        capture,
    } = globals;
    let context = Context {
        within,
        tab,
        held,
        capture,
        ..Context::new(store.clone(), session)
    };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = crate::write(
        &allow::run(command, &context),
        json,
        &mut stdout,
        &mut stderr,
    );
    let length = u64::try_from(stdout.len())
        .unwrap_or(u64::MAX)
        .to_le_bytes();
    [std::slice::from_ref(&code), &length, &stdout, &stderr].concat()
}

/// Whether `command` may run in a keeper: not one that starts or stops the session, reads
/// stdin, or starts a recorder process of its own.
fn kept(command: &SessionCommand) -> bool {
    let stdin = matches!(command, SessionCommand::Cookies {
        action: Some(cookies::Action::Set(set)),
    } if set.reads_stdin());
    let own = matches!(
        command,
        SessionCommand::Open { .. }
            | SessionCommand::Close
            | SessionCommand::Auth { .. }
            | SessionCommand::Recording(_)
    );
    !stdin && !own
}
