//! The `stophium` command line.

use std::io::{self, Write};
use std::process::ExitCode;

const USAGE: &str = "usage: stophium --version";

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    let (mut out, text, code): (Box<dyn Write>, String, ExitCode) = match arg.as_deref() {
        Some("--version" | "-V") => (
            Box::new(io::stdout()),
            format!("stophium {}", env!("CARGO_PKG_VERSION")),
            ExitCode::SUCCESS,
        ),
        _ => (Box::new(io::stderr()), USAGE.to_owned(), ExitCode::from(2)),
    };
    match writeln!(out, "{text}") {
        Ok(()) => code,
        Err(_) => ExitCode::FAILURE,
    }
}
