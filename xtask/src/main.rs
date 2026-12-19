//! Repository gates: `cargo xtask ci` runs every gate, `cargo xtask repo` runs the fast ones.

mod issue;
mod pr;
mod releases;
mod repo;
mod watch;

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, ExitCode};

type Problems = Vec<String>;

/// Generated files: neither the size check nor the pull request size counts them.
const GENERATED: &[&str] = &[
    "Cargo.lock",
    "packages/node/package-lock.json",
    "packages/python/uv.lock",
];

/// Every gate after `repo` and `pr`, one command each, split on spaces.
const CI_STEPS: &[&str] = &[
    "cargo fmt --all --check",
    "python3 -m unittest discover -s chromium/checks -p test_build.py",
    "cargo clippy --workspace --all-targets --all-features --locked -- -D warnings",
    "cargo nextest run --workspace --locked --no-tests=pass",
    "cargo deny check",
    "cargo-machete .",
    "typos",
    "cargo clippy --package stophium --no-default-features --locked -- -D warnings",
    "cargo build --locked --package stophium --features cli",
    "npm ci --prefix packages/node --silent",
    "npm run --prefix packages/node check",
    "npm test --prefix packages/node",
    "uv sync --directory packages/python --locked --quiet",
    "uv run --directory packages/python ruff format --check .",
    "uv run --directory packages/python ruff check .",
    "uv run --directory packages/python basedpyright",
    "uv run --directory packages/python pytest -q",
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let problems = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["ci"] => ci(),
        ["repo"] => repo::check(),
        ["chromium-watch"] => watch::run(false).err().into_iter().collect(),
        ["chromium-watch", "--dry-run"] => watch::run(true).err().into_iter().collect(),
        _ => vec!["usage: cargo xtask ci | repo | chromium-watch [--dry-run]".to_owned()],
    };
    let mut stderr = io::stderr().lock();
    for problem in &problems {
        if writeln!(stderr, "{problem}").is_err() {
            break;
        }
    }
    if problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn ci() -> Problems {
    let mut problems = repo::check();
    problems.extend(pr::check());
    if !problems.is_empty() {
        return problems;
    }
    CI_STEPS
        .iter()
        .find_map(|step| run(step).err())
        .into_iter()
        .collect()
}

fn run(step: &str) -> Result<(), String> {
    let mut words = step.split(' ');
    let program = words.next().unwrap_or_default();
    match Command::new(program).args(words).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err(format!("failed: {step}")),
        Err(error) => Err(format!("{program}: {error}")),
    }
}

/// Runs `program` with `words` split on spaces, then `extra`, and returns its stdout.
fn output(program: &str, words: &str, extra: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(words.split(' '))
        .args(extra)
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("{program} {words} failed: {}", stderr.trim()))
    }
}

fn has_extension(path: &str, extension: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}
