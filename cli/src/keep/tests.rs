use std::io::{Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, fs, iter, thread};

use clap::Parser;
use rustix::fs::{CWD, FileType, Mode, mknodat};
use rustix::process::{Pid, Signal, kill_process_group};

use super::client::{ask, frame};
use super::keeper::{Keeper, end_with, listen, reply, take_in};
use super::{ENV, Request, line};
use crate::allow::Capability;
use crate::identity::random_seed;
use crate::testing::Session;
use crate::{Cli, Commands};

/// The words of `line` for session `test`, unless it names its own.
fn argv(line: &str) -> Vec<String> {
    let test = ["--session", "test"]
        .into_iter()
        .filter(|_| !line.contains("--session"));
    test.chain(line.split(' ')).map(str::to_owned).collect()
}

/// What `keeper` printed for `request`, as its client reads it, or `None` when it yielded.
fn asked(keeper: &mut Keeper, request: Request) -> Option<Vec<u8>> {
    let (client, served) = UnixStream::pair().unwrap();
    thread::scope(|scope| {
        let asking = scope.spawn(|| ask(client, &line(Some(request))).unwrap().break_value());
        keeper.answer(&served).unwrap();
        drop(served);
        asking.join().unwrap()
    })
}

/// What `keeper` printed for `line`, or `None` when it yielded.
fn kept(keeper: &mut Keeper, line: &str) -> Option<Vec<u8>> {
    asked(keeper, Request::here(argv(line)).unwrap())
}

/// What `line` prints in-process.
fn here(session: &Session, line: &str) -> Vec<u8> {
    let cli = Cli::try_parse_from(iter::once("stophium".to_owned()).chain(argv(line)));
    let Ok(Cli {
        command: Commands::Session(command),
        globals,
    }) = cli
    else {
        panic!("{line} is no session command");
    };
    reply(&session.context.store, command, globals, None)
}

#[test]
fn a_keeper_prints_what_a_command_prints_in_process() {
    let session = Session::open(concat!(
        "<p id=out>waiting</p><input id=name>",
        "<button id=go onclick=\"out.textContent = 'clicked'\">go</button>",
    ));
    let mut keeper = Keeper::new(&session.context.store, "test");
    let lines = [
        "get text #out",
        "--json get title",
        "snapshot -i",
        "--json tab list",
        "click #go",
        "get text #out",
        "fill #name Ada",
        "--json get value #name",
        "is visible #go",
        "click #missing",
        "--json click #missing",
        "eval 1",
    ];
    for line in lines {
        assert_eq!(
            kept(&mut keeper, line),
            Some(here(&session, line)),
            "{line}"
        );
    }
    let failed = here(&session, "click #missing");
    assert!(frame(&failed).is_some_and(|(code, _, err)| code == 1 && !err.is_empty()));
    let (_, cut) = failed.split_last().unwrap();
    assert_eq!(frame(cut), None, "a reply whose stderr was cut short");

    let declined = [
        "open about:blank",
        "close",
        "cookies set --curl -",
        "cookies set --curl cookies.txt",
        "screenshot",
        "pdf page.pdf",
        "upload #name name.txt",
        "eval --file page.js",
        "network route * --body @body.json",
        "state save state.json",
        "--session other get url",
        "get",
        "get url --help",
    ];
    for line in declined {
        assert_eq!(kept(&mut keeper, line), None, "{line}");
    }
    let env = vec![None; ENV.len()];
    let request = || Request::here(argv("get url")).unwrap();
    assert_eq!(asked(&mut keeper, Request { env, ..request() }), None);
    let umask = request().umask ^ 0o007;
    assert_eq!(asked(&mut keeper, Request { umask, ..request() }), None);
}

#[test]
fn one_keeper_holds_the_lock_beside_the_record_until_it_ends() {
    let dir = env::temp_dir().join(format!("stophium-keep-{:016x}", random_seed()));
    let (path, lock) = (dir.join("session/keep"), dir.join("session.keep.lock"));
    let (held, listener) = listen(&path, &lock).unwrap().unwrap();
    let mode = |file: &Path| fs::metadata(file).unwrap().permissions().mode() & 0o777;
    let modes = [mode(&dir.join("session")), mode(&path), mode(&lock)];
    assert_eq!(modes, [0o700, 0o600, 0o600], "only its user may reach them");

    let (queue, _queued) = mpsc::channel();
    let started = Instant::now();
    thread::scope(|scope| {
        let second = scope.spawn(|| listen(&path, &lock).unwrap());
        thread::sleep(Duration::from_millis(300));
        thread::spawn(move || take_in(&listener, &queue));
        assert!(second.join().unwrap().is_none(), "a second keeper");
    });
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "it waited for the first"
    );

    fs::remove_dir_all(dir.join("session")).unwrap();
    let closed = Instant::now();
    thread::scope(|scope| {
        let next = scope.spawn(|| listen(&path, &lock).unwrap());
        thread::sleep(Duration::from_millis(300));
        drop(held);
        assert!(
            next.join().unwrap().is_some(),
            "the next keeper, once the first ended"
        );
    });
    let waited = closed.elapsed() >= Duration::from_millis(300);
    assert!(waited, "the lock outlives the session's folder");
    drop(
        listen(&path, &lock)
            .unwrap()
            .expect("a dead keeper's socket is replaced"),
    );

    let fifo = dir.join("fifo.lock");
    mknodat(CWD, &fifo, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    assert!(listen(&path, &fifo).is_err(), "a lock that is no file");
    fs::remove_file(&path).unwrap();
    fs::write(&path, "not a socket").unwrap();
    assert!(listen(&path, &lock).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "not a socket");
    symlink(dir.join("session"), dir.join("link")).unwrap();
    assert!(
        listen(&dir.join("link/keep"), &lock).is_err(),
        "a linked folder"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_reply_being_written_outlasts_the_browser() {
    let session = Session::allowing(&[Capability::Eval], "data:text/html,<p>");
    let store = &session.context.store;
    let mut keeper = Keeper::new(store, "test");
    let pid = Pid::from_raw(store.load("test").unwrap().unwrap().pid).unwrap();
    let (ended, end) = mpsc::channel();
    end_with(pid, move || ended.send(()).unwrap()).unwrap();
    let (mut client, served) = UnixStream::pair().unwrap();
    let asking = line(Request::here(argv("eval 'x'.repeat(2e6)")));
    client.write_all(&asking).unwrap();
    thread::scope(|scope| {
        scope.spawn(move || {
            let mut reply = vec![0; 1 << 16];
            client.read_exact(&mut reply).unwrap();
            kill_process_group(pid, Signal::KILL).unwrap();
            thread::sleep(Duration::from_millis(300));
            assert!(
                end.try_recv().is_err(),
                "the keeper ended in the middle of its reply"
            );
            client.read_to_end(&mut reply).unwrap();
            let whole =
                frame(&reply).is_some_and(|(code, out, _)| code == 0 && out.len() > 2_000_000);
            assert!(whole, "the reply was cut short");
            end.recv_timeout(Duration::from_secs(10))
                .expect("the keeper ends after its reply");
        });
        keeper.answer(&served).unwrap();
        drop(served);
    });
}
