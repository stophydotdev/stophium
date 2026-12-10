use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;
use std::{env, fs, iter, thread};

use clap::Parser;

use super::client::ask;
use super::keeper::{reply, serve};
use super::{ENV, Request, connect, environment, socket};
use crate::testing::Session;
use crate::{Cli, Commands, commands};

/// The words of `line` for session `test`, unless it names its own.
fn argv(line: &str) -> Vec<String> {
    let test = ["--session", "test"]
        .into_iter()
        .filter(|_| !line.contains("--session"));
    test.chain(line.split(' ')).map(str::to_owned).collect()
}

/// Long enough for a keeper on a loaded machine to say it is ready.
const READY: Duration = Duration::from_secs(10);

/// What the keeper at `path` printed for `line`, or `None` when it declined it.
fn kept(path: &Path, line: &str) -> Option<Vec<u8>> {
    let (argv, cwd, env) = (argv(line), env::current_dir().unwrap(), environment());
    ask(
        connect(path)?,
        &Request {
            argv,
            cwd,
            env: env.unwrap(),
        },
        READY,
    )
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
fn a_keeper_prints_what_a_command_prints_in_process_until_its_browser_closes() {
    let session = Session::open(concat!(
        "<p id=out>waiting</p><input id=name>",
        "<button id=go onclick=\"out.textContent = 'clicked'\">go</button>",
    ));
    let store = session.context.store.clone();
    let path = socket(&store, "test").unwrap();
    let keeper = thread::spawn(move || serve(&store, "test"));
    let started = (0..500).any(|_| {
        thread::sleep(Duration::from_millis(10));
        connect(&path).is_some()
    });
    assert!(started, "no keeper listens");
    let mode = fs::metadata(path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700, "only its user may reach the socket");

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
        assert_eq!(kept(&path, line), Some(here(&session, line)), "{line}");
    }
    let declined = [
        "open about:blank",
        "close",
        "cookies set --curl -",
        "--session other get url",
        "get",
        "get url --help",
    ];
    for line in declined {
        assert_eq!(kept(&path, line), None, "{line}");
    }
    let (argv, cwd) = (argv("get url"), env::current_dir().unwrap());
    let elsewhere = Request {
        argv,
        cwd,
        env: vec![None; ENV.len()],
    };
    assert_eq!(ask(connect(&path).unwrap(), &elsewhere, READY), None);

    commands::close(&session.context).unwrap();
    assert_eq!(keeper.join().unwrap(), Ok(()));
    assert!(connect(&path).is_none() && !path.exists());
}
