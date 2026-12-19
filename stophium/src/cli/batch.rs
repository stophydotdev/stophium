//! `batch`: a JSON array of commands, each an argv array such as `["click", "@3kqv"]`, run in
//! order on one session until one fails.

use std::cell::RefCell;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use clap::{Command, CommandFactory, FromArgMatches, Parser};
use serde_json::Value;

use crate::cli::allow;
use crate::cli::commands::{Context, Output};
use crate::cli::dispatch::SessionCommand;
use crate::cli::held::Held;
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
    /// `--capture` patterns to the context's, keeping what `held` keeps and its grants. It prints
    /// what changed on the page when `observe` says so.
    pub(crate) fn run(
        self,
        context: &Context,
        held: Option<Rc<Held>>,
        observe: bool,
    ) -> Result<Output> {
        let context = Context {
            within: self.context.or_else(|| context.within.clone()),
            tab: self.tab.or_else(|| context.tab.clone()),
            held,
            capture: [context.capture.clone(), self.capture].concat(),
            granted: context.granted.clone(),
            observe,
            ..Context::new(context.store.clone(), &context.session)
        };
        allow::run(self.command, &context)
    }
}

/// What a batch did: the output of each command that succeeded, in order, then the failure
/// that stopped it.
#[derive(Default)]
pub(crate) struct Ran {
    pub(crate) outputs: Vec<Output>,
    pub(crate) failure: Option<Failure>,
}

impl Ran {
    /// A batch that stopped before any command ran.
    pub(crate) fn refused(failure: Failure) -> Self {
        let failure = Some(failure);
        Self {
            failure,
            ..Self::default()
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
    let parse = |(argv, number): (&Vec<String>, usize)| {
        Line::parse(argv).map_err(|failure| Failure {
            message: format!("command {number}: {}", failure.message),
            ..failure
        })
    };
    commands.iter().zip(1..).map(parse).collect()
}

/// Runs `lines` in order on the context's session, each in its own `--context` and `--tab` or
/// else the context's, keeping one connection and one dialog guard for all of them: the
/// context's, or else its own. Only the last command prints what changed on the page, since
/// the snapshot before the batch.
pub(crate) fn run(context: &Context, lines: Vec<Line>) -> Ran {
    let mut ran = Ran::default();
    let held = context.held.as_ref().map_or_else(Rc::default, Rc::clone);
    let last = lines.len();
    for (line, number) in lines.into_iter().zip(1..) {
        let observe = context.observe && number == last;
        match line.run(context, Some(Rc::clone(&held)), observe) {
            Ok(output) => ran.outputs.push(output),
            Err(failure) => {
                return Ran {
                    failure: Some(failure),
                    ..ran
                };
            }
        }
    }
    ran
}

/// `stophium batch`: runs the commands given, and prints each result: their texts, or with
/// `--json` one array.
/// Where `batch` takes its commands from.
pub(crate) enum Given {
    /// The JSON on the command line.
    Text(String),
    /// This file's JSON, or stdin's without one.
    File(Option<PathBuf>),
}

pub(crate) fn main(given: Given, context: Result<Context>, json: bool) -> ExitCode {
    let lines = context.and_then(|session| Ok((parse(&read(given)?)?, session)));
    let ran = lines.map_or_else(Ran::refused, |(lines, session)| run(&session, lines));
    let mut stdout = io::stdout().lock();
    let printed = if json {
        writeln!(stdout, "{}", ran.json())
    } else {
        let texts = ran.outputs.iter();
        let failure = ran
            .failure
            .iter()
            .map(|failure| writeln!(io::stderr().lock(), "{failure}"));
        texts
            .map(|output| writeln!(stdout, "{}", output.text))
            .chain(failure)
            .collect()
    };
    if printed.is_ok() && ran.failure.is_none() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn read(given: Given) -> Result<Vec<Vec<String>>> {
    let text = match given {
        Given::Text(text) => Ok(text),
        Given::File(Some(path)) => {
            fs::read_to_string(&path).map_err(|error| Failure::io(&path, error))
        }
        Given::File(None) => {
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

    use super::{Context, Given, parse, read, run};
    use crate::cli::held::Held;
    use crate::cli::testing::{self, Session};
    use crate::failure::Code;

    fn commands(lines: &[&[&str]]) -> Vec<Vec<String>> {
        let line = |argv: &&[&str]| argv.iter().map(|word| (*word).to_owned()).collect();
        lines.iter().map(line).collect()
    }

    #[test]
    fn commands_come_as_an_argument_too() {
        let given = Given::Text(r#"[["fill","@3abc","ada"],["click","@5abc"]]"#.to_owned());
        assert_eq!(
            read(given).unwrap(),
            commands(&[&["fill", "@3abc", "ada"], &["click", "@5abc"]])
        );
        let wrong = read(Given::Text("[\"click\"]".to_owned())).unwrap_err();
        assert_eq!(wrong.code, Code::Usage);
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
        let json = ran.json();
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
