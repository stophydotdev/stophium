//! The keeper's side: take each connection to the session's socket as it comes, and answer
//! them in turn: run a command as its command line would, beside what [`Held`] keeps, or yield
//! the session to the command's own process until that ends.

use std::env;
use std::fs::{self, Permissions};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::iter;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;
use std::{process, thread};

use clap::{CommandFactory, FromArgMatches};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::{FileType, FlockOperation, Mode, OFlags, fchmod, flock, fstat, open};
use rustix::process::{Pid, PidfdFlags, getuid, pidfd_open};

use super::{ACCEPTED, Ask, WAIT, YIELDED, connect, environment, mask, same_user, socket};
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
/// How long a keeper waits on its caller: for the line that asks, and for room to write the
/// reply, so a caller that stopped cannot hold up the commands queued behind it.
const SEND: Duration = Duration::from_secs(1);
/// Held while a reply is written, so the browser's exit cuts off only a command still running.
static REPLYING: Mutex<()> = Mutex::new(());

/// `stophium keep`: serves the session's commands on its socket, saying `ready` on stdout once
/// it listens, until [`IDLE`] passes without a command. It exits once the browser does, in the
/// middle of a command too, whose caller then reports that it may have run.
pub(crate) fn serve(store: &Store, session: &str) -> Result<(), String> {
    let record = store.load(session).map_err(|failure| failure.to_string())?;
    let pid = record.and_then(|record| Pid::from_raw(record.pid));
    let pid = pid.ok_or_else(|| format!("session `{session}` is not running"))?;
    #[expect(
        clippy::exit,
        clippy::disallowed_methods,
        reason = "the command the keeper runs may go on long after its browser is gone, and only \
                  an exit stops it; what its drop handlers would release went with the browser"
    )]
    let exit = || process::exit(0);
    end_with(pid, exit).map_err(|error| format!("pidfd: {error}"))?;
    let path = socket(store, session).ok_or("the session's folder is a relative path")?;
    let lock = store.beside(session, "keep.lock");
    let lock = lock.map_err(|failure| failure.to_string())?;
    let failed = |error: io::Error| format!("{}: {error}", path.display());
    let Some((_lock, listener)) = listen(&path, &lock).map_err(failed)? else {
        return Ok(());
    };
    writeln!(io::stdout().lock(), "ready").map_err(|error| format!("stdout: {error}"))?;
    let (queue, queued) = mpsc::channel();
    let accepting = listener.try_clone().map_err(failed)?;
    thread::spawn(move || take_in(&accepting, &queue));
    let mut keeper = Keeper::new(store, session);
    while let Ok(stream) = queued.recv_timeout(IDLE) {
        keeper.answer(&stream).ok();
    }
    Ok(())
}

/// Calls `exit` from a thread of its own once the browser `pid` exits, after any reply being
/// written is out.
pub(super) fn end_with(pid: Pid, exit: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let exited = pidfd_open(pid, PidfdFlags::empty())?;
    thread::spawn(move || {
        poll(&mut [PollFd::new(&exited, PollFlags::IN)], None).ok();
        let _replying = REPLYING.lock();
        exit();
    });
    Ok(())
}

/// Takes each connection from this user as it comes, says [`ACCEPTED`] and queues it for the
/// keeper, until the keeper is gone. The keeper holds `listener` too, so one that cannot take
/// a connection still listens until it ends, and its callers fail rather than run beside it.
pub(super) fn take_in(listener: &UnixListener, queue: &Sender<UnixStream>) {
    while let Ok((mut stream, _)) = listener.accept() {
        if same_user(&stream)
            && stream.write_all(&[ACCEPTED]).is_ok()
            && queue.send(stream).is_err()
        {
            return;
        }
    }
}

/// Listens on `path` once this keeper holds the session's `lock`, beside the session's record
/// where closing the session leaves it, and keeps it while it runs, so a session has one keeper.
/// While another holds it, waits [`WAIT`] at most for that one to take connections, or to end;
/// `None` then. The folder must be this user's own, not a link, and the lock this user's own
/// file. Only this user may reach the socket; a socket a dead keeper left is removed, and
/// anything else at `path` is left alone.
pub(super) fn listen(path: &Path, lock: &Path) -> io::Result<Option<(OwnedFd, UnixListener)>> {
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder)?;
    let mine = |uid: u32| uid == getuid().as_raw();
    let refused = |what| io::Error::new(ErrorKind::PermissionDenied, what);
    let found = fs::symlink_metadata(folder)?;
    if !found.is_dir() || !mine(found.uid()) {
        return Err(refused("not a folder of this user's"));
    }
    fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    let flags = OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let lock = open(lock, flags, Mode::RUSR | Mode::WUSR)?;
    let held = fstat(&lock)?;
    if FileType::from_raw_mode(held.st_mode) != FileType::RegularFile || !mine(held.st_uid) {
        return Err(refused("not a file of this user's"));
    }
    fchmod(&lock, Mode::RUSR | Mode::WUSR)?;
    let taken = crate::poll::until(WAIT, Duration::from_millis(10), || {
        let taken = flock(&lock, FlockOperation::NonBlockingLockExclusive).is_ok();
        (taken || matches!(connect(path), Ok(Some(_)))).then_some(taken)
    });
    if taken != Some(true) {
        return Ok(None);
    }
    match fs::symlink_metadata(path) {
        Ok(left) if left.file_type().is_socket() && mine(left.uid()) => fs::remove_file(path)?,
        Ok(_) => return Err(refused("not a keeper's socket")),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(Some((lock, listener)))
}

/// What a keeper holds for its commands, and the tree it reads them with, built once.
pub(super) struct Keeper {
    store: Store,
    session: String,
    held: Rc<Held>,
    tree: clap::Command,
    /// [`super::ENV`] and the file mode mask as the keeper sees them.
    env: Option<Vec<Option<String>>>,
    umask: u32,
}

impl Keeper {
    pub(super) fn new(store: &Store, session: &str) -> Self {
        Self {
            store: store.clone(),
            session: session.to_owned(),
            held: Rc::default(),
            tree: Cli::command(),
            env: environment(),
            umask: mask(),
        }
    }

    /// Answers one connection: runs the command it asks for and writes what it printed, or
    /// yields. To yield, it lets go of what it holds, as its dialog guard would answer the
    /// command's dialogs too, without the plan, and its recorder would record its requests
    /// twice; then it waits until the connection closes, as the command ends.
    pub(super) fn answer(&mut self, mut stream: &UnixStream) -> io::Result<()> {
        stream.set_read_timeout(Some(SEND))?;
        stream.set_write_timeout(Some(SEND))?;
        let mut asked = BufReader::new(stream);
        let mut line = Vec::new();
        asked.read_until(b'\n', &mut line)?;
        let Some((command, globals)) = self.take(&line) else {
            self.held = Rc::default();
            stream.write_all(&[YIELDED])?;
            stream.set_read_timeout(None)?;
            return io::copy(&mut asked, &mut io::sink()).map(drop);
        };
        let reply = reply(&self.store, command, globals, Some(Rc::clone(&self.held)));
        let _replying = REPLYING.lock();
        stream.write_all(&reply)
    }

    /// The command `line` asks for, when it runs here as it would in-process: in the keeper's
    /// session, environment and file mode mask, and not one [`kept`] leaves out.
    fn take(&mut self, line: &[u8]) -> Option<(SessionCommand, Globals)> {
        let Ok(Ask::Run(request)) = serde_json::from_slice(line) else {
            return None;
        };
        if self.env.as_ref() != Some(&request.env) || self.umask != request.umask {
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
