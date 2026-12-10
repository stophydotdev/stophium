use std::os::unix::net::UnixStream;
use std::time::Duration;
use std::{env, iter, thread};

use clap::Parser;

use super::client::ask;
use super::keeper::{Keeper, reply};
use super::{ENV, Request, environment};
use crate::testing::Session;
use crate::{Cli, Commands};

/// The words of `line` for session `test`, unless it names its own.
fn argv(line: &str) -> Vec<String> {
    let test = ["--session", "test"]
        .into_iter()
        .filter(|_| !line.contains("--session"));
    test.chain(line.split(' ')).map(str::to_owned).collect()
}

/// Long enough for a keeper on a loaded machine to say it is ready.
const READY: Duration = Duration::from_secs(10);

/// What `keeper` printed for `request`, as its client reads it, or `None` when it declined.
fn asked(keeper: &mut Keeper, request: &Request) -> Option<Vec<u8>> {
    let (client, served) = UnixStream::pair().unwrap();
    thread::scope(|scope| {
        let asking = scope.spawn(|| ask(client, request, READY));
        keeper.answer(served).unwrap();
        asking.join().unwrap()
    })
}

/// What `keeper` printed for `line`, or `None` when it declined it.
fn kept(keeper: &mut Keeper, line: &str) -> Option<Vec<u8>> {
    let (argv, cwd, env) = (argv(line), env::current_dir().unwrap(), environment());
    let env = env.unwrap();
    asked(keeper, &Request { argv, cwd, env })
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
    let declined = [
        "open about:blank",
        "close",
        "cookies set --curl -",
        "--session other get url",
        "get",
        "get url --help",
    ];
    for line in declined {
        assert_eq!(kept(&mut keeper, line), None, "{line}");
    }
    let (argv, cwd) = (argv("get url"), env::current_dir().unwrap());
    let env = vec![None; ENV.len()];
    assert_eq!(asked(&mut keeper, &Request { argv, cwd, env }), None);
}
