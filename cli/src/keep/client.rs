//! A command's side: have the session's keeper run the command line, or run it in-process
//! once the keeper yielded the session to it, or when there is no keeper.

use std::env;
use std::ffi::OsString;
use std::io::{self, ErrorKind, Read, Write};
use std::ops::ControlFlow::{self, Break, Continue};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;

use super::{Request, YIELDED, connect, line, socket};
use crate::dispatch::SessionCommand;
use crate::failure::{Code, Failure};
use crate::session::Store;

/// Runs `command_line` in its session's keeper and returns the exit code of what it
/// printed; else the command runs in-process, holding the connection of a keeper that yielded
/// to it until it ends. A session's commands, `batch` and `mcp` ask the keeper, as one run
/// beside it would race its dialog guard and its writes to the session's record; `close` of
/// the whole browser, which ends the keeper, and every other command do not. A command never
/// runs here once a keeper took its connection, unless the keeper yielded.
pub(crate) fn client(command_line: &[OsString]) -> ControlFlow<ExitCode, Option<UnixStream>> {
    let Some((path, asking, json)) = request(command_line) else {
        return Continue(None);
    };
    let asked = connect(&path).and_then(|took| took.map(|took| ask(took, &asking)).transpose());
    let reply = match asked {
        Ok(None) => return Continue(None),
        Ok(Some(Continue(yielded))) => return Continue(Some(yielded)),
        Ok(Some(Break(reply))) => Ok(reply),
        Err(error) => Err(error),
    };
    Break(ExitCode::from(print(&reply, json)))
}

/// The keeper's socket for `command_line`, the line that asks it, and whether the command
/// line asks for JSON; `None` when it is not for a keeper. One that is not text asks it to yield.
fn request(command_line: &[OsString]) -> Option<(PathBuf, Vec<u8>, bool)> {
    let words = command_line.get(1..)?;
    let first = crate::parse::word(words)?;
    if !SessionCommand::has_subcommand(first) && !matches!(first, "batch" | "mcp") {
        return None;
    }
    let text = words.iter().all(|word| word.to_str().is_some());
    let words = words.iter().map(|word| word.to_string_lossy().into_owned());
    let argv: Vec<String> = words.collect();
    if first == "close" && named(&argv, "--context", "STOPHIUM_CONTEXT").is_none() {
        return None;
    }
    let store = Store::from_env().ok()?;
    let session = named(&argv, "--session", "STOPHIUM_SESSION");
    let path = socket(&store, session.as_deref().unwrap_or("default"))?;
    let json = flags(&argv).any(|word| word == "--json");
    let asking = line(text.then(|| Request::here(argv)).flatten());
    Some((path, asking, json))
}

/// Asks the keeper that took `stream` with `line`: what it printed for the command, or the
/// connection to hold while the command runs here, once it yielded.
pub(super) fn ask(
    mut stream: UnixStream,
    line: &[u8],
) -> io::Result<ControlFlow<Vec<u8>, UnixStream>> {
    stream.write_all(line)?;
    let mut reply = Vec::new();
    (&stream).take(1).read_to_end(&mut reply).ok();
    if reply == [YIELDED] {
        return Ok(Continue(stream));
    }
    stream.read_to_end(&mut reply).ok();
    Ok(Break(reply))
}

/// Prints a keeper's reply and returns its exit code. A reply cut short means the keeper
/// stopped while it had the command; a keeper that did not take it ran nothing.
fn print(reply: &io::Result<Vec<u8>>, json: bool) -> u8 {
    let (mut stdout, mut stderr) = (io::stdout().lock(), io::stderr().lock());
    let failure = match reply.as_deref().map(frame) {
        Ok(Some((code, out, err))) => {
            let printed = stdout.write_all(out).and_then(|()| stderr.write_all(err));
            return if printed.is_ok() { code } else { 1 };
        }
        Ok(None) => Failure::maybe_ran(
            Code::Protocol,
            "the session's keeper stopped while it ran the command",
        ),
        Err(error) if error.kind() == ErrorKind::WouldBlock => Failure::new(
            Code::Protocol,
            "the session's keeper did not take the command within 5 s",
        ),
        Err(error) => Failure::new(Code::Protocol, format!("the session's keeper: {error}")),
    };
    crate::write(&Err(failure), json, &mut stdout, &mut stderr)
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

/// The words of `argv` before `--`.
fn flags(argv: &[String]) -> impl Iterator<Item = &str> {
    argv.iter()
        .map(String::as_str)
        .take_while(|word| *word != "--")
}

/// The value `argv` gives the global flag `flag`, else the variable `variable` when it is set
/// and not empty. The keeper reads the whole command line again and yields to one for another
/// session.
fn named(argv: &[String], flag: &str, variable: &str) -> Option<String> {
    let mut words = flags(argv);
    let mut named = None;
    while let Some(word) = words.next() {
        named = match word.strip_prefix(flag) {
            Some("") => words.next(),
            Some(rest) => rest.strip_prefix('=').or(named),
            None => named,
        };
    }
    let set = env::var(variable).ok().filter(|value| !value.is_empty());
    named.map(str::to_owned).or(set)
}
