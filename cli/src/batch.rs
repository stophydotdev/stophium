//! `batch`: a JSON array of commands, each an argv array such as `["click", "@3kqv"]`, run in
//! order on one session until one fails.

use std::cell::RefCell;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

use clap::{Command, CommandFactory, FromArgMatches, Parser};

use crate::SessionCommand;
use crate::allow;
use crate::commands::{Context, Output};
use crate::failure::{Code, Failure, Result};
use crate::held::Held;

/// One session command as an argv without the binary's name.
#[derive(Parser)]
#[command(name = "stophium", no_binary_name = true)]
pub(crate) struct Line {
    /// The tab for this command instead of the batch's.
    #[arg(long, global = true)]
    pub(crate) tab: Option<String>,
    /// Patterns for requests to record, as on the command line.
    #[arg(long, global = true, value_name = "GLOB")]
    pub(crate) capture: Vec<String>,
    /// The browser context for this command instead of the batch's.
    #[arg(long, global = true)]
    pub(crate) context: Option<String>,
    #[command(subcommand)]
    pub(crate) command: SessionCommand,
}

thread_local! {
    /// The tree of commands lines are read with, built once: building it takes longer than
    /// reading a line with it.
    static TREE: RefCell<Option<Command>> = RefCell::default();
}

impl Line {
    /// Reads `argv` as the command line would, failing with clap's message as `usage`.
    pub(crate) fn parse(argv: &[String]) -> Result<Self> {
        let parsed = TREE.with_borrow_mut(|tree| {
            let tree = tree.get_or_insert_with(Self::command);
            let mut matches = tree.try_get_matches_from_mut(argv)?;
            Self::from_arg_matches_mut(&mut matches).map_err(|error| error.format(tree))
        });
        parsed.map_err(|error| {
            let message = error.to_string();
            let message = message.split("\n\nFor more information").next();
            let message = message.unwrap_or_default().trim_end();
            let message = message.strip_prefix("error: ").unwrap_or(message);
            Failure::new(Code::Usage, message)
        })
    }

    /// Runs the command in its own `--context` and `--tab`, or else the context's, adding its
    /// `--capture` patterns to the context's and keeping what `held` keeps.
    pub(crate) fn run(self, context: &Context, held: Option<Rc<Held>>) -> Result<Output> {
        let context = Context {
            within: self.context.or_else(|| context.within.clone()),
            tab: self.tab.or_else(|| context.tab.clone()),
            held,
            capture: [context.capture.clone(), self.capture].concat(),
            ..Context::new(context.store.clone(), &context.session)
        };
        allow::run(self.command, &context)
    }
}

/// What a batch did: the output of each command that succeeded, in order, then the failure
/// that stopped it.
#[cfg(test)]
pub(crate) struct Ran {
    pub(crate) outputs: Vec<Output>,
    pub(crate) failure: Option<Failure>,
}

/// Reads every command before running any, so a mistake in one leaves the page untouched.
pub(crate) fn parse(commands: &[Vec<String>]) -> Result<Vec<Line>> {
    let parse = |(argv, number): (&Vec<String>, usize)| {
        Line::parse(argv).map_err(|failure| Failure {
            message: format!("command {number}: {}", failure.message),
            ..failure
        })
    };
    commands.iter().zip(1..).map(parse).collect()
}

#[cfg(test)]
pub(crate) fn run(context: &Context, lines: Vec<Line>) -> Ran {
    let mut outputs = Vec::with_capacity(lines.len());
    let failure = execute(context, lines, |output| outputs.push(output)).err();
    Ran { outputs, failure }
}

/// Runs `lines` in order on the context's session, each in its own `--context` and `--tab` or
/// else the context's, keeping one connection and one dialog guard for all of them: the
/// context's, or else its own.
pub(crate) fn execute(
    context: &Context,
    lines: Vec<Line>,
    mut emit: impl FnMut(Output),
) -> Result<()> {
    let held = context.held.as_ref().map_or_else(Rc::default, Rc::clone);
    for line in lines {
        emit(line.run(context, Some(Rc::clone(&held)))?);
    }
    Ok(())
}

/// `stophium batch`: runs the commands in `file`, or on stdin, and prints each result as it
/// finishes: their texts, or with `--json` one array.
pub(crate) fn main(file: Option<&Path>, context: Result<Context>, json: bool) -> ExitCode {
    let prepared = context.and_then(|session| Ok((parse(&read(file)?)?, session)));
    let mut stdout = io::BufWriter::new(io::stdout().lock());
    let status = print(prepared, json, &mut stdout);
    status
        .and_then(|code| stdout.flush().map(|()| code))
        .unwrap_or(ExitCode::FAILURE)
}

fn print(
    prepared: Result<(Vec<Line>, Context)>,
    json: bool,
    out: &mut impl Write,
) -> io::Result<ExitCode> {
    let mut separator = "";
    let mut printed = if json { out.write_all(b"[") } else { Ok(()) };
    let emit = |output: Output| {
        if printed.is_err() {
            return;
        }
        printed = if json {
            let wrote = write!(out, "{separator}{}", output.json);
            separator = ",";
            wrote
        } else {
            writeln!(out, "{}", output.text)
        };
    };
    let result = prepared.and_then(|(lines, context)| execute(&context, lines, emit));
    printed?;
    if let Err(failure) = result {
        if json {
            writeln!(out, "{separator}{}]", failure.json())?;
        } else {
            writeln!(io::stderr().lock(), "{failure}")?;
        }
        return Ok(ExitCode::FAILURE);
    }
    if json {
        writeln!(out, "]")?;
    }
    Ok(ExitCode::SUCCESS)
}

fn read(file: Option<&Path>) -> Result<Vec<Vec<String>>> {
    let text = match file {
        Some(path) => fs::read_to_string(path).map_err(|error| Failure::io(path, error)),
        None => {
            io::read_to_string(io::stdin()).map_err(|error| Failure::io("stdin".as_ref(), error))
        }
    }?;
    serde_json::from_str(&text).map_err(|error| {
        let about = "batch takes a JSON array of commands, each an array of strings";
        Failure::new(Code::Usage, format!("{about}: {error}"))
    })
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::{Context, parse, run};
    use crate::failure::Code;
    use crate::held::Held;
    use crate::testing::{self, Session};

    fn commands(lines: &[&[&str]]) -> Vec<Vec<String>> {
        let line = |argv: &&[&str]| argv.iter().map(|word| (*word).to_owned()).collect();
        lines.iter().map(line).collect()
    }

    #[test]
    fn a_batch_runs_in_order_on_one_connection_and_stops_at_the_first_failure() {
        let session = Session::open(
            "<p id=out>waiting</p><button onclick=\"out.textContent = 'clicked'\">go</button>",
        );
        let unknown = parse(&commands(&[&["click", "button"], &["tap", "button"]]));
        let unknown = unknown.err().unwrap();
        assert_eq!(unknown.code, Code::Usage);
        assert!(
            unknown.message.starts_with("command 2: "),
            "{}",
            unknown.message
        );

        let held = Rc::new(Held::default());
        let context = Context {
            held: Some(Rc::clone(&held)),
            ..session.command()
        };
        let read = commands(&[&["get", "text", "#out"]]);
        let lines = commands(&[
            &["get", "text", "#out"],
            &["click", "button"],
            &["snapshot", "-i"],
            &["get", "text", "#out"],
            &["click", "#missing"],
            &["get", "url"],
        ]);
        let ran = run(&context, parse(&lines).unwrap());
        let texts: Vec<_> = ran
            .outputs
            .iter()
            .map(|output| output.text.as_str())
            .collect();
        assert_eq!((texts[0], texts[3], texts.len()), ("waiting", "clicked", 4));
        assert_eq!(ran.failure.as_ref().unwrap().code, Code::NotFound);
        let mut bytes = Vec::new();
        let status = super::print(
            Ok((parse(&lines).unwrap(), session.command())),
            true,
            &mut bytes,
        );
        assert_eq!(status.unwrap(), std::process::ExitCode::FAILURE);
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 5);
        assert_eq!(json[4]["error"]["code"], "stophium.not_found");
        assert_eq!(
            run(&context, parse(&read).unwrap()).outputs[0].text,
            "clicked"
        );
        testing::open(&context, "<p id=out>next page</p>");
        let next = run(&context, parse(&read).unwrap());
        assert_eq!(next.outputs[0].text, "next page", "{:?}", next.failure);
        assert_eq!(held.opened(), 1);
    }
}
