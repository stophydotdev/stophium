//! A command's side: hand the command line to the session's keeper, or run it in-process.

use std::env;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::time::Duration;

use super::{DECLINED, READY, RUNS, Request, connect, environment, socket};
use crate::failure::{Code, Failure};
use crate::session::Store;

/// How long a command waits for a keeper busy with another command before it runs in-process.
/// An idle keeper answers within a millisecond.
const BUSY: Duration = Duration::from_millis(100);

/// First words of the commands that never go to a keeper: they start or stop the session, serve
/// commands themselves, or are processes stophium starts.
const ELSEWHERE: [&str; 9] = [
    "open",
    "close",
    "keep",
    "mcp",
    "batch",
    "serve",
    "relay",
    "record-helper",
    "trace-helper",
];

/// Runs the command line `line` in its session's keeper and prints what the keeper printed;
/// `None` to run it in-process: no keeper answers, it is busy, or it declined the command.
pub(crate) fn client(line: &[OsString]) -> Option<ExitCode> {
    let words = line.get(1..)?;
    if ELSEWHERE.contains(&crate::parse::word(words)?) {
        return None;
    }
    let words = words.iter().map(|word| word.to_str().map(str::to_owned));
    let argv: Vec<String> = words.collect::<Option<_>>()?;
    let stream = connect(&socket(&Store::from_env().ok()?, &session(&argv))?)?;
    let json = argv
        .iter()
        .take_while(|word| *word != "--")
        .any(|word| word == "--json");
    let cwd = env::current_dir().ok()?;
    let env = environment()?;
    let reply = ask(stream, &Request { argv, cwd, env }, BUSY)?;
    Some(ExitCode::from(print(&reply, json)))
}

/// What the keeper sent once it took `request`, or `None` when it stayed busy for `busy`, is
/// gone or declined it, so nothing ran.
pub(super) fn ask(mut stream: UnixStream, request: &Request, busy: Duration) -> Option<Vec<u8>> {
    let mut said = [DECLINED];
    stream.set_read_timeout(Some(busy)).ok()?;
    stream
        .read_exact(&mut said)
        .ok()
        .filter(|()| said == [READY])?;
    stream.set_read_timeout(None).ok()?;
    stream.write_all(&serde_json::to_vec(request).ok()?).ok()?;
    stream.shutdown(Shutdown::Write).ok()?;
    stream
        .read_exact(&mut said)
        .ok()
        .filter(|()| said == [RUNS])?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).ok();
    Some(reply)
}

/// Prints a keeper's reply (the exit code, the length of stdout, stdout, then stderr) and
/// returns its exit code. A reply cut short means the keeper stopped while it ran the command.
fn print(reply: &[u8], json: bool) -> u8 {
    let parts = reply.split_first().and_then(|(code, rest)| {
        let (length, rest) = rest.split_first_chunk()?;
        let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
        rest.split_at_checked(length).map(|parts| (*code, parts))
    });
    let (mut stdout, mut stderr) = (io::stdout().lock(), io::stderr().lock());
    let Some((code, (out, err))) = parts else {
        let stopped = "the session's keeper stopped while it ran the command";
        let stopped = Err(Failure::maybe_ran(Code::Protocol, stopped));
        return crate::write(&stopped, json, &mut stdout, &mut stderr);
    };
    let printed = stdout.write_all(out).and_then(|()| stderr.write_all(err));
    if printed.is_ok() { code } else { 1 }
}

/// The session `argv` names with `--session`, else `STOPHIUM_SESSION`, else `default`. The
/// keeper reads the whole command line again and declines one for another session.
fn session(argv: &[String]) -> String {
    let mut words = argv
        .iter()
        .map(String::as_str)
        .take_while(|word| *word != "--");
    let mut named = None;
    while let Some(word) = words.next() {
        named = match word.strip_prefix("--session") {
            Some("") => words.next(),
            Some(rest) => rest.strip_prefix('=').or(named),
            None => named,
        };
    }
    let set = env::var("STOPHIUM_SESSION")
        .ok()
        .filter(|name| !name.is_empty());
    named
        .map(str::to_owned)
        .or(set)
        .unwrap_or_else(|| "default".to_owned())
}
