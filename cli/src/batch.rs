//! `batch`: a JSON array of commands, each an argv array such as `["click", "@e3kqv"]`, run in
//! order on one session until one fails.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

use clap::Parser;
use serde_json::Value;

use crate::SessionCommand;
use crate::allow;
use crate::commands::{Context, Output};
use crate::failure::{Code, Failure, Result};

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

impl Line {
    /// Reads `argv` as the command line would, failing with clap's message as `usage`.
    pub(crate) fn parse(argv: &[String]) -> Result<Self> {
        Self::try_parse_from(argv).map_err(|error| {
            let message = error.to_string();
            let message = message.split("\n\nFor more information").next();
            let message = message.unwrap_or_default().trim_end();
            Failure::new(
                Code::Usage,
                message.strip_prefix("error: ").unwrap_or(message),
            )
        })
    }
}

/// What a batch did: the output of each command that succeeded, in order, then the failure
/// that stopped it.
pub(crate) struct Ran {
    pub(crate) outputs: Vec<Output>,
    pub(crate) failure: Option<Failure>,
}

impl Ran {
    /// A batch that stopped before any command ran.
    pub(crate) fn refused(failure: Failure) -> Self {
        Self {
            outputs: Vec::new(),
            failure: Some(failure),
        }
    }

    /// One entry per command that ran: its JSON, or the failure's for the one that failed.
    pub(crate) fn json(&self) -> Value {
        let outputs = self.outputs.iter().map(|output| output.json.clone());
        outputs
            .chain(self.failure.iter().map(Failure::json))
            .collect()
    }
}

/// Reads every command before running any, so a mistake in one leaves the page untouched.
pub(crate) fn parse(commands: &[Vec<String>]) -> Result<Vec<Line>> {
    commands
        .iter()
        .zip(1..)
        .map(|(argv, number)| {
            Line::parse(argv).map_err(|failure| Failure {
                message: format!("command {number}: {}", failure.message),
                ..failure
            })
        })
        .collect()
}

/// Runs `lines` in order on the context's session, each in its own `--context` and `--tab` or
/// else the context's, keeping one connection and one dialog guard for all of them: the
/// context's, or else its own.
pub(crate) fn run(context: &Context, lines: Vec<Line>) -> Ran {
    let mut ran = Ran {
        outputs: Vec::new(),
        failure: None,
    };
    let held = context.held.as_ref().map_or_else(Rc::default, Rc::clone);
    for line in lines {
        let context = Context {
            store: context.store.clone(),
            session: context.session.clone(),
            within: line.context.or_else(|| context.within.clone()),
            tab: line.tab.or_else(|| context.tab.clone()),
            held: Some(Rc::clone(&held)),
            capture: [context.capture.clone(), line.capture].concat(),
            budget: Rc::default(),
        };
        match allow::run(line.command, &context) {
            Ok(output) => ran.outputs.push(output),
            Err(failure) => {
                ran.failure = Some(failure);
                break;
            }
        }
    }
    ran
}

/// `stophium batch`: runs the commands in `file`, or on stdin, and prints each result: their
/// texts, or with `--json` one array.
pub(crate) fn main(file: Option<&Path>, context: Result<Context>, json: bool) -> ExitCode {
    let lines = context.and_then(|session| Ok((parse(&read(file)?)?, session)));
    let ran = lines.map_or_else(Ran::refused, |(lines, session)| run(&session, lines));
    let mut stdout = io::stdout().lock();
    let printed = if json {
        writeln!(stdout, "{}", ran.json())
    } else {
        print_texts(&mut stdout, &ran)
    };
    if printed.is_ok() && ran.failure.is_none() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn print_texts(stdout: &mut impl Write, ran: &Ran) -> io::Result<()> {
    for output in &ran.outputs {
        writeln!(stdout, "{}", output.text)?;
    }
    if let Some(failure) = &ran.failure {
        writeln!(io::stderr().lock(), "{failure}")?;
    }
    Ok(())
}

fn read(file: Option<&Path>) -> Result<Vec<Vec<String>>> {
    let text = match file {
        Some(path) => fs::read_to_string(path),
        None => io::read_to_string(io::stdin()),
    };
    let text = text.map_err(|error| {
        let source = file.map_or_else(|| "stdin".to_owned(), |path| path.display().to_string());
        Failure::new(Code::Io, format!("{source}: {error}"))
    })?;
    serde_json::from_str(&text).map_err(|error| {
        Failure::new(
            Code::Usage,
            format!("batch takes a JSON array of commands, each an array of strings: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{parse, run};
    use crate::failure::Code;
    use crate::testing::Session;

    fn commands(lines: &[&[&str]]) -> Vec<Vec<String>> {
        let line = |argv: &&[&str]| argv.iter().map(|word| (*word).to_owned()).collect();
        lines.iter().map(line).collect()
    }

    #[test]
    fn a_batch_runs_in_order_and_stops_at_the_first_failure() {
        let session = Session::open("<button onclick=\"this.textContent = 'done'\">go</button>");
        let unknown = parse(&commands(&[&["click", "button"], &["tap", "button"]]));
        let unknown = unknown.err().unwrap();
        assert_eq!(unknown.code, Code::Usage);
        assert!(
            unknown.message.starts_with("command 2: "),
            "{}",
            unknown.message
        );

        let lines = parse(&commands(&[
            &["click", "button"],
            &["get", "text", "button"],
            &["click", "#missing"],
            &["get", "url"],
        ]))
        .unwrap();
        let ran = run(&session.context, lines);
        assert_eq!(ran.outputs.len(), 2);
        assert_eq!(ran.outputs[1].text, "done");
        assert_eq!(ran.failure.as_ref().unwrap().code, Code::NotFound);
        let json = ran.json();
        assert_eq!(json.as_array().unwrap().len(), 3);
        assert_eq!(json[2]["error"]["code"], "stophium.not_found");
    }
}
