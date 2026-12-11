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
//!
//! Each file holds one JSON line per entry, appended as each is recorded. A file that passes
//! [`ROTATE_BYTES`] is moved aside, replacing the one moved aside before, so a session keeps at
//! most two of each.

mod recorder;
pub(crate) mod route;
#[cfg(test)]
mod tests;

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde_json::{Map, Value, json};

use crate::commands::{Context, Output};
use crate::failure::{Failure, Result};
use crate::flow::FlowCommand;
use crate::wait;
use crate::{SessionCommand, TabAction};
pub(crate) use recorder::{Kept, Recording, Shared, add, settle};

/// How many entries a listing shows at most: the newest.
const SHOWN: usize = 500;
/// The size past which a file is moved aside before the next entry.
const ROTATE_BYTES: u64 = 64 << 20;
/// The requests that matched a `--capture` pattern, each with its response and body.
const NETWORK: &str = "network.jsonl";
/// What the page reported, and every request that failed, from the source [`REQUEST`].
const CONSOLE: &str = "console.jsonl";
const REQUEST: &str = "request";

/// One recorded entry, as its JSON line holds it.
type Entry = Map<String, Value>;

/// Commands that read what commands recorded.
#[derive(Subcommand)]
pub(crate) enum ReportCommand {
    /// Read the requests that `--capture` recorded.
    #[command(subcommand)]
    Network(NetworkCommand),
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
    #[command(flatten)]
    Route(route::RouteCommand),
}

pub(crate) fn run(context: &Context, command: ReportCommand) -> Result<Output> {
    let folder = folder(context)?;
    let (pattern, body) = match command {
        ReportCommand::Console => return reports(&folder, |_, from| from != REQUEST, "nothing"),
        ReportCommand::Errors => {
            let errors = |level: &str, from: &str| level == "error" && from != "network";
            return reports(&folder, errors, "no errors");
        }
        ReportCommand::Network(NetworkCommand::Requests { clear: true, .. }) => {
            return clear(&folder.join(NETWORK));
        }
        ReportCommand::Network(NetworkCommand::Requests { pattern, .. }) => (pattern, false),
        ReportCommand::Network(NetworkCommand::Responses { pattern, body }) => (pattern, body),
        ReportCommand::Network(NetworkCommand::Route(command)) => {
            return route::run(context, command);
        }
    };
    let wanted = |url: &str| {
        pattern
            .as_deref()
            .is_none_or(|glob| wait::glob(glob, url, true))
    };
    let entries = read(&folder.join(NETWORK), |entry| wanted(field(entry, "url")))?;
    let (mut lines, mut json) = (Vec::new(), Vec::new());
    for mut entry in entries {
        lines.push(summary(&entry));
        let base64 = entry.get("base64") == Some(&Value::Bool(true));
        if let Some(Value::String(text)) = entry.remove("body").filter(|_| body) {
            lines.push(format!("{}\n", text.trim_end()));
            let parsed = serde_json::from_str(&text).ok().filter(|_| !base64);
            entry.insert("body".to_owned(), parsed.unwrap_or(Value::String(text)));
        }
        json.push(Value::Object(entry));
    }
    let joined = lines.join("\n");
    let text = match joined.trim_end() {
        "" => {
            "no captured requests: give `--capture <glob>` to open, click or another command \
               that acts"
        }
        text => text,
    };
    Ok(Output {
        text: text.to_owned(),
        json: Value::Array(json),
    })
}

/// A captured request as one line: method, status or error, type, address, size, and whether
/// its body is in base64 or cut short.
fn summary(entry: &Entry) -> String {
    let status = entry.get("status").filter(|status| status.is_i64());
    let error = || Some(entry.get("error")?.as_str()?.to_owned());
    let status = status.map(Value::to_string).or_else(error);
    let status = status.as_deref().unwrap_or("-");
    let size = entry.get("size").and_then(Value::as_f64);
    let size = size.map_or_else(String::new, |size| format!(" {size} bytes"));
    let [method, kind, url] = ["method", "type", "url"].map(|key| field(entry, key));
    let mut line = format!("{method} {status} {kind} {url}{size}");
    for flag in ["base64", "truncated"] {
        if entry.get(flag) == Some(&Value::Bool(true)) {
            line = format!("{line} {flag}");
        }
    }
    line
}

/// Whether `command` acts on the page or opens one, and so runs beside a recorder. `open`
/// starts its own, once the browser runs.
pub(crate) fn records(command: &SessionCommand) -> bool {
    matches!(
        command,
        SessionCommand::Back(_)
            | SessionCommand::Forward(_)
            | SessionCommand::Reload(_)
            | SessionCommand::Act(_)
            | SessionCommand::Flow(FlowCommand::Wait(_))
            | SessionCommand::Tab {
                action: Some(TabAction::New { .. })
            }
            | SessionCommand::Window { .. }
    )
}

/// Runs `command` beside a recorder of the session's browser: the one a long-lived `batch` or
/// `mcp` keeps, else one of its own. A pool's job runs one only once it asks with `--capture`.
/// With `--capture` patterns, it then waits briefly for the requests they matched to finish.
pub(crate) fn recorded(
    context: &Context,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let found = context.store.load(&context.session);
    let (Ok(Some(record)), Ok(folder)) = (found, folder(context)) else {
        return command();
    };
    let riding = context
        .held
        .is_none()
        .then(|| recorder::Riding::start(folder.clone(), &context.capture));
    if let Some(riding) = riding.flatten() {
        let outcome = command();
        if !context.capture.is_empty() {
            riding.settle();
        }
        return outcome;
    }
    if let Some(within) = context.held.as_ref().and_then(|held| held.within.as_ref()) {
        return within.recorded(&context.capture, command);
    }
    let own = Kept::default();
    let kept = context.held.as_ref().map_or(&own, |held| &held.recorder);
    let start = || recorder::start(&record.ws_url, folder);
    kept.on(&record.ws_url, start, |recorder| {
        add(recorder.shared(), &context.capture);
    });
    let outcome = command();
    if !context.capture.is_empty() {
        kept.with(|recorder| settle(recorder.shared(), || recorder.running()));
    }
    own.end();
    outcome
}

/// Where the command's recorder writes and its reports read: its pool job's own folder, else
/// the session's.
fn folder(context: &Context) -> Result<PathBuf> {
    match context.held.as_ref().and_then(|held| held.within.as_ref()) {
        Some(within) => Ok(within.folder.clone()),
        None => context.store.folder(&context.session),
    }
}

/// The text of `key` in `entry`, or nothing.
fn field<'e>(entry: &'e Entry, key: &str) -> &'e str {
    entry.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The newest reports that `keep` keeps by level and source, one line each; `none` says there
/// were none.
fn reports(folder: &Path, keep: impl Fn(&str, &str) -> bool, none: &str) -> Result<Output> {
    let kept = |entry: &Entry| keep(field(entry, "level"), field(entry, "source"));
    let entries = read(&folder.join(CONSOLE), kept)?;
    let line = |entry: &Entry| {
        let url = entry.get("url").and_then(Value::as_str);
        let url = url.map_or_else(String::new, |url| format!(" {url}"));
        let [level, source, text] = ["level", "source", "text"].map(|key| field(entry, key));
        format!("{level} {source}: {text}{url}")
    };
    let lines: Vec<String> = entries.iter().map(line).collect();
    let text = if lines.is_empty() {
        format!("{none} reported while commands acted on the page")
    } else {
        lines.join("\n")
    };
    let json = Value::Array(entries.into_iter().map(Value::Object).collect());
    Ok(Output { text, json })
}

/// Appends `entry` as one line, first moving the file aside once it passed [`ROTATE_BYTES`].
fn append(path: &Path, entry: &Value) -> std::io::Result<()> {
    if fs::metadata(path).is_ok_and(|file| file.len() > ROTATE_BYTES) {
        fs::rename(path, aside(path))?;
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}

/// The newest [`SHOWN`] entries that `keep` keeps, from the file and the one moved aside,
/// oldest first. A line that does not read, such as one still being written, is skipped.
fn read(path: &Path, keep: impl Fn(&Entry) -> bool) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for file in [aside(path), path.to_owned()] {
        let text = match fs::read_to_string(&file) {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            text => text.map_err(|error| Failure::io(path, error))?,
        };
        let lines = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok());
        entries.extend(lines.filter(&keep));
    }
    Ok(entries.split_off(entries.len().saturating_sub(SHOWN)))
}

/// Removes the file and the one moved aside.
fn clear(path: &Path) -> Result<Output> {
    for file in [aside(path), path.to_owned()] {
        if let Err(error) = fs::remove_file(&file)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(Failure::io(path, error));
        }
    }
    let text = "cleared the captured requests".to_owned();
    Ok(Output {
        text,
        json: json!({"cleared": true}),
    })
}

fn aside(path: &Path) -> PathBuf {
    path.with_extension("old.jsonl")
}
