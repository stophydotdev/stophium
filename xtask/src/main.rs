//! Repository gates: `cargo xtask ci` runs every gate, `cargo xtask repo` runs the fast ones.

mod chromium;
mod pr;
mod repo;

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
    let task = std::env::args().nth(1);
    let result = match task.as_deref() {
        Some("ci") => ci(),
        Some("repo") => repo::check(),
        _ => Err(vec!["usage: cargo xtask ci | repo".to_owned()]),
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
