use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::{env, fs, iter, thread};

use clap::Parser;

use super::client::{ask, frame};
use super::keeper::{Keeper, listen, reply};
use super::{ENV, Request};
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

/// What `keeper` printed for `request`, as its client reads it, or `None` when it declined.
fn asked(keeper: &mut Keeper, request: &Request) -> Option<Vec<u8>> {
    let (client, served) = UnixStream::pair().unwrap();
    thread::scope(|scope| {
        let asking = scope.spawn(|| ask(client, request));
        keeper.answer(served).unwrap();
        asking.join().unwrap()
    })
}

/// What `keeper` printed for `line`, or `None` when it declined it.
fn kept(keeper: &mut Keeper, line: &str) -> Option<Vec<u8>> {
    asked(keeper, &Request::here(argv(line)).unwrap())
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
    let elsewhere = Request::here(argv("get url")).unwrap();
    assert_eq!(asked(&mut keeper, &Request { env, ..elsewhere }), None);
}

#[test]
fn a_keeper_listens_only_while_it_holds_the_lock_and_removes_only_a_stale_socket() {
    let dir = env::temp_dir().join(format!("stophium-keep-{:016x}", random_seed()));
    let path = dir.join("session/keep");
    let (lock, listener) = listen(&path).unwrap();
    let mode = fs::metadata(dir.join("session"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700, "only its user may reach the socket");
    drop(listener);
    assert!(
        listen(&path).is_err(),
        "a second keeper while the first holds the lock"
    );
    assert!(path.exists(), "the first keeper's socket stays");
    drop(lock);
    drop(listen(&path).expect("a dead keeper's socket is replaced"));

    fs::remove_file(&path).unwrap();
    fs::write(&path, "not a socket").unwrap();
    assert!(listen(&path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "not a socket");
    symlink(dir.join("session"), dir.join("link")).unwrap();
    assert!(listen(&dir.join("link/keep")).is_err(), "a linked folder");
    fs::remove_dir_all(dir).unwrap();
}
