//! Repository gates: `cargo xtask ci` runs every gate, `cargo xtask repo` runs the fast ones.

mod chromium;
mod pr;
mod rebase_issue;
mod releases;
mod repo;
mod watch;

use std::io::{self, Write};
use std::process::{Command, ExitCode};

type Problems = Vec<String>;

const CI_STEPS: &[&[&str]] = &[
    &["cargo", "fmt", "--all", "--check"],
    &[
        "cargo",
        "clippy",
        "--workspace",
        "--all-targets",
        "--all-features",
        "--locked",
        "--",
        "-D",
        "warnings",
    ],
    &[
        "cargo",
        "nextest",
        "run",
        "--workspace",
        "--locked",
        "--no-tests=pass",
    ],
    &["cargo", "deny", "check"],
    &["cargo-machete", "."],
    &["typos"],
    &["cargo", "build", "--locked", "--package", "stophium"],
    &["npm", "ci", "--prefix", "packages/node", "--silent"],
    &["npm", "run", "--prefix", "packages/node", "check"],
    &["npm", "test", "--prefix", "packages/node"],
    &[
        "uv",
        "sync",
        "--directory",
        "packages/python",
        "--locked",
        "--quiet",
    ],
    &[
        "uv",
        "run",
        "--directory",
        "packages/python",
        "ruff",
        "format",
        "--check",
        ".",
    ],
    &[
        "uv",
        "run",
        "--directory",
        "packages/python",
        "ruff",
        "check",
        ".",
    ],
    &[
        "uv",
        "run",
        "--directory",
        "packages/python",
        "basedpyright",
    ],
    &[
        "uv",
        "run",
        "--directory",
        "packages/python",
        "pytest",
        "-q",
    ],
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.split_first() {
        Some((task, [])) if task == "ci" => ci(),
        Some((task, [])) if task == "repo" => repo::check(),
        Some((task, rest)) if task == "chromium-watch" => watch::run(rest),
        _ => Err(vec![
            "usage: cargo xtask ci | repo | chromium-watch [--dry-run]".to_owned(),
        ]),
    };
    report(result)
}

fn ci() -> Result<(), Problems> {
    repo::check()?;
    pr::check()?;
    for step in CI_STEPS {
        run(step).map_err(|problem| vec![problem])?;
    }
    Ok(())
}

fn run(step: &[&str]) -> Result<(), String> {
    let Some((program, args)) = step.split_first() else {
        return Ok(());
    };
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|error| format!("{program}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("failed: {}", step.join(" ")))
    }
}

fn report(result: Result<(), Problems>) -> ExitCode {
    let Err(problems) = result else {
        return ExitCode::SUCCESS;
    };
    let mut stderr = io::stderr().lock();
    for problem in &problems {
        if writeln!(stderr, "{problem}").is_err() {
            break;
        }
    }
    ExitCode::FAILURE
}
