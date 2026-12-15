//! `--allow downloads`: files a page downloads. There is no daemon, so every command of a
//! session that allows them runs beside a watch that tells Chromium to save each download under
//! its guid in the session's folder and enforces the limits of [`stophium_core::downloads`].
//! `stophium downloads` hands the files that finished to the working directory under safe
//! names. A download that outlives the command that started it keeps downloading; the next
//! `stophium downloads --wait` waits for it. Without the watch Chromium forgets the setting, so
//! a file that finished between commands has lost the name its page suggested: it is called
//! `download`.

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use stophium_core::downloads::{self, Budget, Saved, is_guid};

use crate::allow::Capability;
use crate::cdp::{Connection, Event, text};
use crate::commands::{Context, Output};
use crate::failure::{Failure, Result};
use crate::tab::Attached;
use crate::watch::{self, Handler, Watch};

const IN_FLIGHT: &str = ".crdownload";
const NAME: &str = ".name";
const KEPT: &str = "kept";
const POLL: Duration = Duration::from_millis(50);

/// The session's downloads: where Chromium saves them, and where finished ones wait to be
/// handed over.
struct Folders {
    saving: PathBuf,
    kept: PathBuf,
}

impl Folders {
    fn of(context: &Context) -> Result<Self> {
        let session = context.store.folder(&context.session)?;
        let mut path = session.join("downloads");
        if let Some(name) = &context.within {
            let owner = context.store.load(&context.session)?.unwrap_or_default();
            let record = crate::contexts::find(context, name, &owner)?;
            let id = record.context_id.as_deref().unwrap_or_default();
            let validated = crate::session::file_name(id, "context")?;
            path.push(Path::new(&validated).with_extension(""));
        }
        let saving = std::path::absolute(path).map_err(|error| Failure::io(&session, error))?;
        let kept = saving.join(KEPT);
        fs::create_dir_all(&kept).map_err(|error| Failure::io(&kept, error))?;
        Ok(Self { saving, kept })
    }

    /// The files Chromium finished, by guid, and how many are still running.
    fn scan(&self) -> Result<(Vec<Saved>, usize)> {
        let files =
            downloads::list(&self.saving).map_err(|error| Failure::io(&self.saving, error))?;
        let running = files
            .iter()
            .filter(|file| file.name.ends_with(IN_FLIGHT))
            .count();
        let done = files
            .into_iter()
            .filter(|file| is_guid(&file.name))
            .collect();
        Ok((done, running))
    }
}

/// How long a command that acted on a page keeps the watch after it is done: a download the
/// command started may not have begun yet, and Chromium forgets the setting once the watch
/// goes.
pub(crate) const SETTLE: Duration = Duration::from_millis(500);

/// Runs `command` beside a watch that saves what the page downloads, when the session allows
/// downloads, and keeps the watch `settle` longer.
pub(crate) fn saving(
    context: &Context,
    settle: Duration,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let Some(record) = context
        .record()?
        .filter(|record| record.allowed.contains(&Capability::Downloads))
    else {
        return command();
    };
    let folders = Folders::of(context)?;
    let kept = downloads::list(&folders.kept).unwrap_or_default();
    let waiting = folders.scan().map_or_default(|(done, _)| done);
    let held = kept.iter().chain(&waiting);
    let budget = Budget::new(held.clone().map(|file| file.size).sum(), held.count());
    let saver = Saver {
        folder: folders.saving,
        context_id: context.within.as_ref().and(record.context_id),
        budget,
    };
    let watch = Watch::start(&record.ws_url, Arc::new(()), saver);
    let outcome = command();
    thread::sleep(settle);
    watch.into_iter().for_each(Watch::end);
    outcome
}

/// The watch's side: it names each download for the page's suggestion, and cancels one that
/// would pass a limit.
struct Saver {
    folder: PathBuf,
    context_id: Option<String>,
    budget: Budget,
}

impl Saver {
    fn params(&self, mut params: Value) -> Value {
        if let (Some(id), Some(fields)) = (&self.context_id, params.as_object_mut()) {
            fields.insert("browserContextId".into(), json!(id));
        }
        params
    }

    /// Forgets the name of a download that was not kept.
    fn end(&mut self, guid: &str, completed: bool) {
        if self.budget.finish(guid, completed).is_none() {
            fs::remove_file(self.folder.join(format!("{guid}{NAME}"))).ok();
        }
    }
}

impl Handler for Saver {
    fn attach(&mut self, _connection: &mut Connection, _tab: &Attached, _open: bool) {}

    fn ready(&mut self, connection: &mut Connection) {
        let behavior = json!({"behavior": "allowAndName", "downloadPath": self.folder,
            "eventsEnabled": true});
        connection
            .call("Browser.setDownloadBehavior", self.params(behavior), None)
            .ok();
    }

    fn event(&mut self, connection: &mut Connection, event: &Event) {
        let params = &event.params;
        let Some(guid) = text(params, "/guid").filter(|guid| is_guid(guid)) else {
            return;
        };
        let state = text(params, "/state");
        let cancel = match (event.method.as_str(), state) {
            ("Browser.downloadWillBegin", _) => {
                let name = text(params, "/suggestedFilename").unwrap_or_default();
                fs::write(self.folder.join(format!("{guid}{NAME}")), name).ok();
                self.budget.begin(guid, name)
            }
            ("Browser.downloadProgress", Some("inProgress")) => {
                let received = params["receivedBytes"].as_u64().unwrap_or(0);
                let total = params["totalBytes"].as_u64().unwrap_or(0);
                self.budget.grow(guid, received.max(total))
            }
            ("Browser.downloadProgress", Some("completed" | "canceled")) => {
                self.end(guid, state == Some("completed"));
                false
            }
            _ => false,
        };
        if cancel {
            let call = self.params(json!({"guid": guid}));
            connection.send("Browser.cancelDownload", call, None).ok();
        }
    }
}

/// `stophium downloads`: moves the files that finished into the working directory, and prints
/// them. With `--wait`, it first waits up to that many milliseconds for a download to finish.
pub(crate) fn run(context: &Context, wait: u64) -> Result<Output> {
    let here = std::env::current_dir().map_err(|error| Failure::io(Path::new("."), error))?;
    collect(context, Duration::from_millis(wait), &here)
}

/// Waits until no download is running and one has finished, or until `wait` is up, then moves
/// every finished file to `into`. A file over a limit is deleted instead.
fn collect(context: &Context, wait: Duration, into: &Path) -> Result<Output> {
    watch::ready();
    let folders = Folders::of(context)?;
    let start = Instant::now();
    let (finished, running) = loop {
        let (finished, running) = folders.scan()?;
        let waiting = !downloads::list(&folders.kept)
            .unwrap_or_default()
            .is_empty();
        let settled = running == 0 && (!finished.is_empty() || waiting);
        if settled || start.elapsed() >= wait {
            break (finished, running);
        }
        thread::sleep(POLL.min(wait.saturating_sub(start.elapsed())));
    };
    let mut dropped = 0;
    for file in finished {
        let source = folders.saving.join(&file.name);
        let sidecar = folders.saving.join(format!("{}{NAME}", file.name));
        let suggested = fs::read_to_string(&sidecar).unwrap_or_default();
        let saved = downloads::publish(&folders.kept, &source, &suggested, true)
            .map_err(|error| Failure::io(&source, error))?;
        dropped += usize::from(saved.is_none());
        fs::remove_file(sidecar).ok();
    }
    let kept = downloads::list(&folders.kept).map_err(|error| Failure::io(&folders.kept, error))?;
    let mut handed = Vec::new();
    for file in kept {
        let source = folders.kept.join(&file.name);
        let path = downloads::place(&source, into).map_err(|error| Failure::io(&source, error))?;
        handed.push((file.size, path));
    }
    Ok(report(&handed, running, dropped))
}

fn report(handed: &[(u64, PathBuf)], running: usize, dropped: usize) -> Output {
    let lines: Vec<String> = handed
        .iter()
        .map(|(size, path)| format!("{} ({size} bytes)", path.display()))
        .collect();
    let mut text = if lines.is_empty() {
        "no downloads".to_owned()
    } else {
        lines.join("\n")
    };
    if running > 0 {
        text = format!("{text}\n{running} still downloading");
    }
    if dropped > 0 {
        text = format!("{text}\n{dropped} dropped during collection");
    }
    let files: Vec<Value> = handed
        .iter()
        .map(|(size, path)| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            json!({"name": name, "size": size, "path": path})
        })
        .collect();
    Output::new(
        text,
        json!({"downloads": files, "running": running, "dropped": dropped}),
    )
}
