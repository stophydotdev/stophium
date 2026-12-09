//! What the page did on the network and reported, recorded while commands act on it. Each such
//! command runs beside a recorder: a thread with its own DevTools connection, attached to every
//! tab with Chromium's `Network` and `Log` domains on. It writes each request whose address
//! matches a `--capture` pattern, with its body, to the session's folder, and also what the
//! page reported and every request that failed. A long-lived `batch` or `mcp` keeps one
//! recorder for all its commands, so it records between them too.
//!
//! Neither domain shows the page a client: unlike `Runtime` and `Console`, neither reads the
//! page's objects. The page's own console calls and uncaught exceptions reach a client only
//! through those two, so reading them waits for a buffer inside Chromium.

mod files;
mod recorder;
#[cfg(test)]
mod tests;
mod watcher;

use std::path::Path;

use clap::Subcommand;
use serde::Serialize;
use serde_json::{Value, json};

use crate::SessionCommand;
use crate::commands::{Context, Output};
use crate::failure::{Code, Failure, Result};
use crate::flow::FlowCommand;
use crate::wait;
use files::{CONSOLE, Captured, NETWORK, REQUEST, Reported, SHOWN};
pub(crate) use recorder::Kept;

/// Commands that read what commands recorded.
#[derive(Subcommand)]
pub(crate) enum ReportCommand {
    /// Read the requests that `--capture` recorded.
    Network {
        #[command(subcommand)]
        what: NetworkCommand,
    },
    /// Print what the page reported while commands acted on it: network errors,
    /// interventions, violations and deprecations. The page's own console calls are not here
    /// yet: reading them unseen needs a buffer inside Chromium, which comes later.
    Console,
    /// Print the requests that failed and the errors the page reported while commands acted on
    /// it. Uncaught exceptions are not here yet: reading them unseen needs a buffer inside
    /// Chromium, which comes later.
    Errors,
}

#[derive(Subcommand)]
pub(crate) enum NetworkCommand {
    /// List the captured requests, oldest first: method, status, type, address and size.
    Requests {
        /// Only addresses that match this pattern, where `*` stands for any run of characters.
        #[arg(long = "match", value_name = "GLOB")]
        pattern: Option<String>,
        /// Forget every captured request.
        #[arg(long, conflicts_with = "pattern")]
        clear: bool,
    },
    /// Print the captured responses, oldest first. With `--json`, JSON bodies come parsed.
    Responses {
        /// Only addresses that match this pattern, where `*` stands for any run of characters.
        #[arg(long = "match", value_name = "GLOB")]
        pattern: Option<String>,
        /// Print each response's body.
        #[arg(long)]
        body: bool,
    },
}

pub(crate) fn run(context: &Context, command: ReportCommand) -> Result<Output> {
    let folder = context.store.folder(&context.session)?;
    let errors = |entry: &Reported| entry.level == "error" && entry.source != "network";
    match command {
        ReportCommand::Network {
            what: NetworkCommand::Requests { clear: true, .. },
        } => {
            let path = folder.join(NETWORK);
            files::clear(&path).map_err(|error| io(&path, &error))?;
            Ok(Output {
                text: "cleared the captured requests".to_owned(),
                json: json!({"cleared": true}),
            })
        }
        ReportCommand::Network {
            what: NetworkCommand::Requests { pattern, .. },
        } => listed(captured(&folder, pattern.as_deref())?, false),
        ReportCommand::Network {
            what: NetworkCommand::Responses { pattern, body },
        } => listed(captured(&folder, pattern.as_deref())?, body),
        ReportCommand::Console => reports(&folder, |entry| entry.source != REQUEST, "nothing"),
        ReportCommand::Errors => reports(&folder, errors, "no errors"),
    }
}

/// Whether `command` acts on the page, and so runs beside a recorder. `open` starts its own,
/// once the browser runs.
pub(crate) fn records(command: &SessionCommand) -> bool {
    matches!(
        command,
        SessionCommand::Back(_)
            | SessionCommand::Forward(_)
            | SessionCommand::Reload(_)
            | SessionCommand::Act(_)
            | SessionCommand::Flow(FlowCommand::Wait(_))
    )
}

/// Runs `command` beside a recorder of the session's browser. With `--capture` patterns, it
/// then waits briefly for the requests they matched to finish.
pub(crate) fn recorded(
    context: &Context,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let found = context.store.load(&context.session);
    let (Ok(Some(record)), Ok(folder)) = (found, context.store.folder(&context.session)) else {
        return command();
    };
    let patterns = context.capture.clone();
    let settle = !patterns.is_empty();
    if let Some(held) = &context.held {
        let url = &record.ws_url;
        let more = patterns.clone();
        let start = || recorder::start(url, folder, patterns);
        held.recorder
            .on(url, start, |recorder| recorder.shared().add(more));
        let outcome = command();
        if settle {
            held.recorder.with(recorder::settle);
        }
        return outcome;
    }
    let recorder = recorder::start(&record.ws_url, folder, patterns);
    let outcome = command();
    if let Some(recorder) = recorder {
        if settle {
            recorder::settle(&recorder);
        }
        recorder.stop();
    }
    outcome
}

/// Whether `url` matches `pattern`, where `*` stands for any run of characters, `/` included.
pub(crate) fn matches(pattern: &str, url: &str) -> bool {
    wait::glob(&pattern.replace('*', "**"), url)
}

/// The newest captured requests whose address matches `pattern`.
fn captured(folder: &Path, pattern: Option<&str>) -> Result<Vec<Captured>> {
    let path = folder.join(NETWORK);
    let entries: Vec<Captured> = files::read(&path).map_err(|error| io(&path, &error))?;
    let wanted = |entry: &Captured| pattern.is_none_or(|pattern| matches(pattern, &entry.url));
    Ok(newest(entries.into_iter().filter(wanted).collect()))
}

/// One line per request; with `body`, each body after its line. In JSON a body that reads as
/// JSON comes parsed.
fn listed(entries: Vec<Captured>, body: bool) -> Result<Output> {
    if entries.is_empty() {
        return Ok(Output {
            text: "no captured requests: give `--capture <glob>` to open, click or another command that acts".to_owned(),
            json: json!([]),
        });
    }
    let mut lines = Vec::new();
    let mut list = Vec::new();
    for mut entry in entries {
        let status = entry.status.map(|status| status.to_string());
        let status = status
            .or_else(|| entry.error.clone())
            .unwrap_or_else(|| "-".to_owned());
        let size = entry
            .size
            .map_or_else(String::new, |size| format!(" {size} bytes"));
        lines.push(format!(
            "{} {status} {} {}{size}",
            entry.method, entry.kind, entry.url
        ));
        let text = entry.body.take().filter(|_| body);
        let mut json = to_json(&entry)?;
        if let (Some(text), Some(fields)) = (text, json.as_object_mut()) {
            let parsed = serde_json::from_str(&text).ok().filter(|_| !entry.base64);
            lines.push(format!("{}\n", text.trim_end()));
            fields.insert("body".to_owned(), parsed.unwrap_or(Value::String(text)));
        }
        list.push(json);
    }
    Ok(Output {
        text: lines.join("\n").trim_end().to_owned(),
        json: Value::Array(list),
    })
}

/// The newest reports that `keep` keeps, one line each; `none` says there were none.
fn reports(folder: &Path, keep: impl Fn(&Reported) -> bool, none: &str) -> Result<Output> {
    let path = folder.join(CONSOLE);
    let entries: Vec<Reported> = files::read(&path).map_err(|error| io(&path, &error))?;
    let entries = newest(entries.into_iter().filter(keep).collect());
    let lines: Vec<String> = entries
        .iter()
        .map(|entry| {
            let url = entry
                .url
                .as_ref()
                .map_or_else(String::new, |url| format!(" {url}"));
            format!("{} {}: {}{url}", entry.level, entry.source, entry.text)
        })
        .collect();
    let text = if lines.is_empty() {
        format!("{none} reported while commands acted on the page")
    } else {
        lines.join("\n")
    };
    Ok(Output {
        text,
        json: to_json(&entries)?,
    })
}

fn newest<T>(mut entries: Vec<T>) -> Vec<T> {
    entries.drain(..entries.len().saturating_sub(SHOWN));
    entries
}

fn to_json(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| Failure::new(Code::Io, error.to_string()))
}

fn io(path: &Path, error: &std::io::Error) -> Failure {
    Failure::new(Code::Io, format!("{}: {error}", path.display()))
}
