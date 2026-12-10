//! The keeper's side: listen on the session's socket and run each command it is handed as the
//! command line would, beside what [`Held`] keeps.

use std::env;
use std::fs::{self, Metadata, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::iter;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;
use std::{process, thread};

use clap::{CommandFactory, FromArgMatches};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use rustix::net::sockopt::{Timeout, set_socket_timeout};
use rustix::process::{Pid, PidfdFlags, getuid, pidfd_open, umask};

use super::{DECLINED, READY, RUNS, Request, environment, same_user, socket};
use crate::act::ActCommand;
use crate::capture::CaptureCommand;
use crate::commands::Context;
use crate::dispatch::SessionCommand;
use crate::held::Held;
use crate::network::{NetworkCommand, ReportCommand, route};
use crate::session::Store;
use crate::{Cli, Commands, Globals, allow, cookies};

/// How long a keeper waits for its next command before it exits.
const IDLE: Duration = Duration::from_mins(30);
/// How long a keeper waits on its caller: for the command line once it said it is ready, and
/// for room to write the reply, so a caller that stopped cannot hold up the commands queued
/// behind it.
const SEND: Duration = Duration::from_secs(1);

/// `stophium keep`: serves the session's commands on its socket, saying `ready` on stdout once
/// it listens, until [`IDLE`] passes without a command (Linux applies a socket's receive timeout
/// to `accept`). A thread waits on the browser's pidfd and ends the keeper once the browser
/// exits, in the middle of a command too, whose caller then reports that it may have run.
pub(crate) fn serve(store: &Store, session: &str) -> Result<(), String> {
    let record = store.load(session).map_err(|failure| failure.to_string())?;
    let pid = record.and_then(|record| Pid::from_raw(record.pid));
    let pid = pid.ok_or_else(|| format!("session `{session}` is not running"))?;
    end_with(pid).map_err(|error| format!("pidfd: {error}"))?;
    let path = socket(store, session).ok_or("the session's folder is a relative path")?;
    let failed = |error: io::Error| format!("{}: {error}", path.display());
    let (_lock, listener) = listen(&path).map_err(failed)?;
    let idle = set_socket_timeout(&listener, Timeout::Recv, Some(IDLE));
    idle.map_err(|error| failed(error.into()))?;
    writeln!(io::stdout().lock(), "ready").map_err(|error| format!("stdout: {error}"))?;
    let mut keeper = Keeper::new(store, session);
    while let Ok((stream, _)) = listener.accept() {
        keeper.answer(stream).ok();
    }
    Ok(())
}

/// Ends the keeper once the browser `pid` exits, from a thread of its own.
#[expect(
    clippy::exit,
    clippy::disallowed_methods,
    reason = "the command the keeper runs may go on long after its browser is gone, and only \
              an exit stops it; what its drop handlers would release went with the browser"
)]
fn end_with(pid: Pid) -> io::Result<()> {
    let exited = pidfd_open(pid, PidfdFlags::empty())?;
    thread::spawn(move || {
        poll(&mut [PollFd::new(&exited, PollFlags::IN)], None).ok();
        process::exit(0)
    });
    Ok(())
}

/// Listens on `path` once this keeper holds the session's lock, `keep.lock` beside it, which
/// it keeps while it runs, so a session has one keeper. The folder must be this user's own, not
/// a link, and only this user may open it; a socket a dead keeper left is removed, and anything
/// else at `path` is left alone.
pub(super) fn listen(path: &Path) -> io::Result<(OwnedFd, UnixListener)> {
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder)?;
    let mine = |found: &Metadata| found.uid() == getuid().as_raw();
    let found = fs::symlink_metadata(folder)?;
    if !found.is_dir() || !mine(&found) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "not a folder of this user's",
        ));
    }
    fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    let flags = OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let lock = open(path.with_extension("lock"), flags, Mode::RUSR | Mode::WUSR)?;
    flock(&lock, FlockOperation::NonBlockingLockExclusive)?;
    match fs::symlink_metadata(path) {
        Ok(left) if left.file_type().is_socket() && mine(&left) => fs::remove_file(path)?,
        Ok(_) => {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                "not a keeper's socket",
            ));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok((lock, UnixListener::bind(path)?))
}

/// What a keeper holds for its commands, and the tree it reads them with, built once.
pub(super) struct Keeper {
    store: Store,
    session: String,
    held: Rc<Held>,
    tree: clap::Command,
    /// [`super::ENV`] as the keeper sees it.
    env: Option<Vec<Option<String>>>,
}

impl Keeper {
    pub(super) fn new(store: &Store, session: &str) -> Self {
        Self {
            store: store.clone(),
            session: session.to_owned(),
            held: Rc::default(),
            tree: Cli::command(),
            env: environment(),
        }
    }

    /// Answers one connection from this user: ready, then whether it runs the command, then
    /// the command's reply. A command it declines runs in its caller's process, so it first
    /// lets go of what it holds: its dialog guard would answer that command's dialogs too,
    /// without the plan, and its recorder would record its requests twice.
    pub(super) fn answer(&mut self, mut stream: UnixStream) -> io::Result<()> {
        if !same_user(&stream) {
            return Ok(());
        }
        stream.write_all(&[READY])?;
        stream.set_read_timeout(Some(SEND))?;
        stream.set_write_timeout(Some(SEND))?;
        let mut request = Vec::new();
        stream.read_to_end(&mut request)?;
        let Some((command, globals)) = self.take(&request) else {
            self.held = Rc::default();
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
        umask(Mode::from_raw_mode(request.umask));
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
/// exit code, the lengths of stdout and stderr, stdout, then stderr.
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
    let length = |part: &[u8]| u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes();
    let (out, err) = (length(&stdout), length(&stderr));
    [std::slice::from_ref(&code), &out, &err, &stdout, &stderr].concat()
}

/// Whether `command` may run in a keeper: it reads or writes no file its caller names, reads
/// no stdin, and neither starts nor stops the browser or any other process, so it does the
/// same in either process. The rest run in the caller's. Every command is listed, so a new one
/// is sorted here before it builds.
fn kept(command: &SessionCommand) -> bool {
    use SessionCommand as S;
    match command {
        S::Cookies {
            action: Some(cookies::Action::Set(set)),
        } => set.curl.is_none(),
        S::Eval(eval) => eval.file.is_none(),
        S::Report(ReportCommand::Network(NetworkCommand::Route(route))) => {
            route::body_file(route).is_none()
        }
        S::Act(ActCommand::Upload { .. })
        | S::Capture(CaptureCommand::Pdf { .. })
        | S::Open { .. }
        | S::Close
        | S::Screenshot { .. }
        | S::State { .. }
        | S::Auth { .. }
        | S::Recording(_) => false,
        S::Back(_)
        | S::Forward(_)
        | S::Reload(_)
        | S::Challenge
        | S::Get { .. }
        | S::Tab { .. }
        | S::Window { .. }
        | S::Context { .. }
        | S::Sessions
        | S::Cookies { .. }
        | S::Storage { .. }
        | S::Read(_)
        | S::Act(_)
        | S::Flow(_)
        | S::Capture(_)
        | S::Set { .. }
        | S::Highlight { .. }
        | S::Report(_) => true,
    }
}
