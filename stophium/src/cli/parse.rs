//! Reading the command line. Building clap's whole tree of commands takes longer than most
//! session commands spend with the browser, so a command whose first word names one part of
//! the tree is read with that part alone, from the same definitions. Whatever that part cannot
//! read, `--help`, `--version` and every mistake among it, is read again with the whole tree,
//! which prints what it always has.

use std::ffi::OsString;

use clap::{
    Arg, ArgAction, ArgGroup, Args, Command, FromArgMatches, Parser, Subcommand, value_parser,
};

use crate::cli::act::ActCommand;
use crate::cli::capture::CaptureCommand;
use crate::cli::dispatch::{Get, TabAction};
use crate::cli::flow::FlowCommand;
use crate::cli::network::ReportCommand;
use crate::cli::read::ReadCommand;
use crate::{cdp::eval, cli::Cli, cli::Globals, net::challenge, state::cookies, state::storage};

/// The command line, as the whole tree reads it.
pub(crate) fn cli() -> Cli {
    let args: Vec<OsString> = std::env::args_os().collect();
    part(&args).unwrap_or_else(|| Cli::parse_from(args))
}

/// `args` read with the part of the tree its first word names; `None` when no part covers
/// that word or the part cannot read them.
fn part(args: &[OsString]) -> Option<Cli> {
    let mut command = with(word(args.get(1..)?)?)?;
    let mut matches = command.try_get_matches_from_mut(args).ok()?;
    Cli::from_arg_matches_mut(&mut matches).ok()
}

/// The first word that is neither a global flag nor its value; `None` once another flag
/// comes first.
fn word(args: &[OsString]) -> Option<&str> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let arg = arg.to_str()?;
        let flag = |name: &str| arg.strip_prefix(name).filter(|rest| rest.starts_with('='));
        match arg {
            "--json" => {}
            "--session" | "--context" | "--tab" | "--capture" => {
                args.next()?;
            }
            _ if ["--session", "--context", "--tab", "--capture"]
                .into_iter()
                .any(|name| flag(name).is_some()) => {}
            _ if arg.starts_with('-') => return None,
            word => return Some(word),
        }
    }
    None
}

/// The global flags and the part of the tree that holds the command `word`.
fn with(word: &str) -> Option<Command> {
    let top = Globals::augment_args(Command::new("stophium"));
    let alone = |command: Command| Some(top.clone().subcommand(command));
    if ReadCommand::has_subcommand(word) {
        return Some(ReadCommand::augment_subcommands(top));
    }
    if ActCommand::has_subcommand(word) {
        return Some(ActCommand::augment_subcommands(top));
    }
    if FlowCommand::has_subcommand(word) {
        return Some(FlowCommand::augment_subcommands(top));
    }
    if CaptureCommand::has_subcommand(word) {
        return Some(CaptureCommand::augment_subcommands(top));
    }
    if ReportCommand::has_subcommand(word) {
        return Some(ReportCommand::augment_subcommands(top));
    }
    match word {
        "get" => alone(Get::augment_subcommands(variant("get", "Get", []))),
        "tab" => alone(TabAction::augment_subcommands(variant("tab", "Tab", []))),
        "cookies" => {
            let cookies = variant("cookies", "Cookies", []);
            alone(cookies::Action::augment_subcommands(cookies))
        }
        "eval" => alone(eval::Eval::augment_args(Command::new("eval"))),
        "back" => alone(challenge::Wait::augment_args(Command::new("back"))),
        "forward" => alone(challenge::Wait::augment_args(Command::new("forward"))),
        "reload" => alone(challenge::Wait::augment_args(Command::new("reload"))),
        "storage" => {
            let area = Arg::new("area")
                .value_name("AREA")
                .required(true)
                .value_parser(value_parser!(storage::Area))
                .action(ArgAction::Set);
            let storage = variant("storage", "Storage", ["area"]).arg(area);
            alone(storage::Action::augment_subcommands(storage))
        }
        "highlight" => {
            let target = Arg::new("target")
                .value_name("TARGET")
                .value_parser(value_parser!(String))
                .action(ArgAction::Set);
            alone(variant("highlight", "Highlight", ["target"]).arg(target))
        }
        _ => None,
    }
}

/// The command a struct variant of a `Subcommand` enum makes, before its fields: the derive
/// groups the fields under the variant's name.
fn variant<const N: usize>(
    name: &'static str,
    group: &'static str,
    fields: [&'static str; N],
) -> Command {
    Command::new(name).group(ArgGroup::new(group).multiple(true).args(fields))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use clap::parser::ValueSource;
    use clap::{ArgMatches, CommandFactory};

    use super::{part, with, word};
    use crate::cli::Cli;

    /// Each command line a part reads, written as on the command line.
    const LINES: &[&str] = &[
        "get text #out",
        "--json get html p",
        "get value @e1abc --session s",
        "--session=s get attr #a href",
        "get count li",
        "get box #go --tab AB12",
        "get styles #go color width",
        "get url",
        "get title --context c --json",
        "is visible #go",
        "snapshot -i --max-chars 99",
        "snapshot",
        "click @e2kqv --capture */api --capture */b",
        "fill #name Ada",
        "type #email hi",
        "press Control+a",
        "keydown Shift",
        "select #plan Pro Team",
        "mouse move 10 10",
        "scroll down 100",
        "find label Name fill Ada",
        "upload #file a.txt b.txt",
        "wait 1",
        "wait --ref #go --timeout 50",
        "wait --text Sign",
        "wait --fn true",
        "dialog accept yes",
        "dialog clear",
        "frame main",
        "pdf page.pdf",
        "console",
        "network requests --match *api*",
        "network route */no --abort",
        "network unroute */no",
        "tab",
        "tab list",
        "tab new http://a.test/",
        "cookies",
        "cookies set k v",
        "eval 1+1",
        "back",
        "reload --challenge-wait 5s",
        "storage local",
        "storage session set k v",
        "highlight #go",
        "highlight",
    ];

    fn args(line: &str) -> Vec<OsString> {
        ["stophium"]
            .into_iter()
            .chain(line.split(' '))
            .map(OsString::from)
            .collect()
    }

    /// What `matches` read for `id`: its raw values, where they came from and where they were.
    type Read = (
        Option<Vec<OsString>>,
        Option<ValueSource>,
        Option<Vec<usize>>,
    );

    fn read(matches: &ArgMatches, id: &str) -> Read {
        let raw = matches.try_get_raw(id).ok().flatten();
        let raw = raw.map(|raw| raw.map(OsString::from).collect());
        let indices = matches.indices_of(id).map(Iterator::collect);
        (raw, matches.value_source(id), indices)
    }

    /// Fails unless both read the same values from the same places, the commands below
    /// included.
    fn same(whole: &ArgMatches, part: &ArgMatches, line: &str) {
        for id in whole.ids().chain(part.ids()) {
            let id = id.as_str();
            assert_eq!(read(whole, id), read(part, id), "{line}: --{id}");
        }
        assert_eq!(whole.subcommand(), part.subcommand(), "{line}");
    }

    #[test]
    fn a_part_reads_its_commands_as_the_whole_tree_does() {
        for line in LINES {
            let args = args(line);
            let whole = Cli::command().try_get_matches_from(&args).unwrap();
            let mut part = with(word(&args[1..]).unwrap()).unwrap();
            let part = part.try_get_matches_from_mut(&args).unwrap();
            same(&whole, &part, line);
        }
    }

    #[test]
    fn what_a_part_cannot_read_goes_to_the_whole_tree() {
        let lines = [
            "--help",
            "get text --help",
            "-h get url",
            "get text",
            "get",
            "--version",
            "open http://a.test/",
            "click",
            "wait",
            "storage",
            "storage nowhere",
            "x y",
            "--session",
            "--json --json get url",
            "get text a b",
            "-- get url",
        ];
        for line in lines {
            assert!(part(&args(line)).is_none(), "{line}");
        }
    }
}
