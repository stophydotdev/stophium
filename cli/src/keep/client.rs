//! A command's side: hand the command line to the session's keeper, or run it in-process.

use std::env;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

use clap::Subcommand;

use super::{DECLINED, READY, RUNS, Request, connect, socket};
use crate::dispatch::SessionCommand;
use crate::failure::{Code, Failure};
use crate::session::Store;

/// Runs the command line `line` in its session's keeper and prints what the keeper printed;
/// `None` to run it in-process: no keeper listens, or it declined the command and let go of
/// what it holds. A session's commands, `batch` and `mcp` go to the keeper and wait while it
/// runs another, as one run beside it would race its dialog guard; `close`, which ends the
/// keeper, and every other command do not. A line the keeper cannot be handed as it is, as
/// one that is not text, goes as an empty one, which it declines.
pub(crate) fn client(line: &[OsString]) -> Option<ExitCode> {
    let words = line.get(1..)?;
    let first = crate::parse::word(words)?;
    let sessions = SessionCommand::has_subcommand(first) && first != "close";
    if !sessions && !matches!(first, "batch" | "mcp") {
        return None;
    }
    let text = words.iter().all(|word| word.to_str().is_some());
    let words = words.iter().map(|word| word.to_string_lossy().into_owned());
    let argv: Vec<String> = words.collect();
    let stream = connect(&socket(&Store::from_env().ok()?, &session(&argv))?)?;
    let json = argv
        .iter()
        .take_while(|word| *word != "--")
        .any(|word| word == "--json");
    let request = text.then(|| Request::here(argv)).flatten();
    let reply = ask(stream, &request.unwrap_or_default())?;
    Some(ExitCode::from(print(&reply, json)))
}

/// What the keeper sent once it took `request`, or `None` when it is gone or declined it, so
/// nothing ran.
pub(super) fn ask(mut stream: UnixStream, request: &Request) -> Option<Vec<u8>> {
    let mut said = [DECLINED];
    stream
        .read_exact(&mut said)
        .ok()
        .filter(|()| said == [READY])?;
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

/// Prints a keeper's reply and returns its exit code. A reply cut short means the keeper
/// stopped while it ran the command.
fn print(reply: &[u8], json: bool) -> u8 {
    let (mut stdout, mut stderr) = (io::stdout().lock(), io::stderr().lock());
    let Some((code, out, err)) = frame(reply) else {
        let stopped = "the session's keeper stopped while it ran the command";
        let stopped = Err(Failure::maybe_ran(Code::Protocol, stopped));
        return crate::write(&stopped, json, &mut stdout, &mut stderr);
    };
    let printed = stdout.write_all(out).and_then(|()| stderr.write_all(err));
    if printed.is_ok() { code } else { 1 }
}

/// The exit code, stdout and stderr in a keeper's reply: the code, the lengths of stdout and
/// stderr, then both; `None` unless the reply is that long exactly.
pub(super) fn frame(reply: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (code, rest) = reply.split_first()?;
    let (out, rest) = rest.split_first_chunk()?;
    let (err, parts) = rest.split_first_chunk()?;
    let length = |bytes: &[u8; 8]| usize::try_from(u64::from_le_bytes(*bytes)).ok();
    let (stdout, stderr) = parts.split_at_checked(length(out)?)?;
    (stderr.len() == length(err)?).then_some((*code, stdout, stderr))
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
