//! `eval`: JavaScript the user allowed, run in the page's own main world.

use std::fs;
use std::path::PathBuf;

use serde_json::json;

use crate::cdp::eval::{evaluate, value};
use crate::cli::commands::{Context, Output};
use crate::cli::scope::Scope;
use crate::failure::{Failure, Result};

/// The script `eval` runs: on the command line, or read from a file.
#[derive(clap::Args)]
pub(crate) struct Eval {
    /// JavaScript to run in the page. Prints the value of its last expression, after a promise
    /// settles: a string as it is, anything else as JSON.
    #[arg(required_unless_present = "file", conflicts_with = "file")]
    script: Option<String>,
    /// Read the script from this file. Outside the working directory it needs `--allow files`.
    #[arg(long, value_name = "PATH")]
    pub(crate) file: Option<PathBuf>,
}

/// Runs the script in the main world of the frame commands work in. [`crate::cli::allow`] checks
/// first that the session allows `eval`, and `files` too for a script file outside the
/// working directory. A script that throws, or a promise that rejects, fails with what it
/// threw; it ran.
pub(crate) fn run(context: &Context, eval: Eval) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let script = match eval.file {
        Some(path) => fs::read_to_string(&path).map_err(|error| Failure::io(&path, error))?,
        None => eval.script.unwrap_or_default(),
    };
    let result = evaluate(&mut scope.frame, &script);
    scope.save(context)?;
    let value = value(&result?);
    Ok(Output {
        text: value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned),
        json: json!({ "value": value }),
    })
}
