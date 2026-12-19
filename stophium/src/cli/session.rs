//! Named sessions: one browser each, found again by later commands through a small file.
//!
//! There is no daemon. The browser itself keeps running; each command reads the session's
//! file, connects to the browser's DevTools address, does its job and exits.

mod private;
#[cfg(test)]
mod tests;

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::browser::launch::{self, Detached, Options, Started};
use crate::browser::limit::Limits;
use crate::cdp::Connection;
use crate::cli::allow::Capability;
use crate::cli::carried::Carried;
use crate::failure::{Code, Failure, Result};

/// What a later command needs to reach a session's browser and clean up after it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) pid: i32,
    /// When the browser started, so a pid another process took since is never signaled.
    #[serde(default)]
    pub(crate) start_time: Option<u64>,
    pub(crate) ws_url: String,
    pub(crate) profile: PathBuf,
    pub(crate) owns_profile: bool,
    /// The tab the last command used, which commands without `--tab` use again.
    #[serde(default)]
    pub(crate) tab: Option<String>,
    #[serde(default)]
    pub(crate) carried: Carried,
    /// What `--allow` let this session do beyond reading and acting on the page.
    #[serde(default)]
    pub(crate) allowed: Vec<Capability>,
    /// What `--limit` lets each command spend.
    #[serde(default)]
    pub(crate) limits: Limits,
    /// The shared HTTP cache the browser holds, if it got it.
    #[serde(default)]
    pub(crate) shared_cache: Option<PathBuf>,
    /// The browser context whose tabs its commands use: the default one for a session, its
    /// own for a `stophium context`. `None`, where Chromium did not name it, uses every tab.
    #[serde(default)]
    pub(crate) context_id: Option<String>,
}

/// How a session that was running ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Closed {
    Stopped,
    Stale,
}

/// The folder that holds one file per session.
#[derive(Clone)]
pub(crate) struct Store {
    dir: PathBuf,
}

impl Store {
    /// The `sessions` folder in [`crate::home::cache`].
    pub(crate) fn from_env() -> Result<Self> {
        Ok(Self::at(crate::home::cache()?.join("sessions")))
    }

    pub(crate) fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The session's record, or `None` when it has none.
    pub(crate) fn load(&self, name: &str) -> Result<Option<Record>> {
        read(&self.path(name)?)
    }

    pub(crate) fn save(&self, name: &str, record: &Record) -> Result<()> {
        write(&self.path(name)?, record)
    }

    /// The names of every session with a record, sorted.
    pub(crate) fn names(&self) -> Result<Vec<String>> {
        names(&self.dir)
    }

    /// The folder of the session's context records.
    pub(crate) fn contexts(&self, name: &str) -> Result<PathBuf> {
        self.beside(name, "contexts")
    }

    /// The running browser for `name`, after clearing a record whose browser is gone.
    pub(crate) fn running(&self, name: &str) -> Result<Option<(Record, Connection)>> {
        let Some(record) = self.load(name)? else {
            return Ok(None);
        };
        if let Ok(connection) = Connection::open(&record.ws_url) {
            return Ok(Some((record, connection)));
        }
        self.end(name, &record, false)?;
        Ok(None)
    }

    /// The session's browser, started with `options` when it is not running yet. The flag
    /// says whether this call started it.
    pub(crate) fn open(&self, name: &str, options: &Options) -> Result<(Record, Connection, bool)> {
        if let Some((record, connection)) = self.running(name)? {
            return Ok((record, connection, false));
        }
        options
            .identity
            .device()
            .map_err(|error| Failure::new(Code::Usage, error))?;
        let browser = launch::launch_detached(options);
        let browser = browser.map_err(|error| Failure::new(Code::Launch, error))?;
        let (started, profile, owns_profile) = (
            browser.started,
            browser.profile.clone(),
            browser.owns_profile,
        );
        let kept = self.keep(name, options, browser);
        if kept.is_err() {
            started.stop();
            owns_profile.then(|| launch::remove_profile(&profile));
        }
        kept
    }

    /// Saves the record of a browser this command started. Until it is saved, no later command
    /// can find the browser, so on failure the caller still owns it and ends it.
    fn keep(
        &self,
        name: &str,
        options: &Options,
        browser: Detached,
    ) -> Result<(Record, Connection, bool)> {
        let mut connection = Connection::open(&browser.ws_url)?;
        let contexts = connection.call("Target.getBrowserContexts", json!({}), None);
        let default = contexts
            .ok()
            .and_then(|reply| Some(reply.get("defaultBrowserContextId")?.as_str()?.to_owned()));
        let record = Record {
            pid: browser.pid,
            start_time: browser.started.start_time,
            ws_url: browser.ws_url,
            profile: browser.profile,
            owns_profile: browser.owns_profile,
            allowed: options.allowed.clone(),
            limits: options.limits,
            shared_cache: browser.shared_cache,
            context_id: default,
            ..Record::default()
        };
        self.save(name, &record)?;
        Ok((record, connection, true))
    }

    /// Stops the session's browser and removes its record and any profile it made. Returns
    /// `None` when there was no session, and [`Closed::Stale`] when its browser no longer
    /// answered: then it is signaled only if its recorded start time still matches.
    ///
    /// `Browser.close` comes first because it lets Chromium write cookies and storage to
    /// the profile. Signals alone stop the network service before it flushes them. A browser
    /// that held the shared cache counts as closed once the cache is free for the next one.
    pub(crate) fn close(&self, name: &str) -> Result<Option<Closed>> {
        crate::cli::recording::end_all(self, name);
        let Some(record) = self.load(name)? else {
            return Ok(None);
        };
        let answered = Connection::open(&record.ws_url)
            .map(|mut connection| connection.call("Browser.close", json!({}), None).ok())
            .is_ok();
        self.end(name, &record, answered)?;
        Ok(Some(if answered {
            Closed::Stopped
        } else {
            Closed::Stale
        }))
    }

    /// Stops the browser, signaling it only when its recorded start time still matches or,
    /// for a record without one, when it answered; then removes the record and the profile.
    fn end(&self, name: &str, record: &Record, answered: bool) -> Result<()> {
        match record.start_time {
            Some(start_time) => Started {
                pid: record.pid,
                start_time: Some(start_time),
            }
            .stop(),
            None if answered => launch::stop_group(record.pid),
            None => {}
        }
        if let Some(cache) = &record.shared_cache {
            launch::wait_free(cache);
        }
        self.forget(name, record)
    }

    /// The folder that holds what the session's commands recorded, such as captured requests.
    /// It goes with the session, and only its owner can read it.
    pub(crate) fn folder(&self, name: &str) -> Result<PathBuf> {
        let folder = self.beside(name, "")?;
        private::dir(&folder)?;
        Ok(folder)
    }

    fn forget(&self, name: &str, record: &Record) -> Result<()> {
        if record.owns_profile {
            launch::remove_profile(&record.profile);
        }
        fs::remove_dir_all(self.folder(name)?).ok();
        fs::remove_dir_all(self.contexts(name)?).ok();
        remove(&self.path(name)?)
    }

    /// A file beside the session's record, named for what the session keeps in it.
    pub(crate) fn beside(&self, name: &str, extension: &str) -> Result<PathBuf> {
        Ok(self.path(name)?.with_extension(extension))
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        Ok(self.dir.join(file_name(name, "session")?))
    }
}

/// `name.json`, for a `what` name that cannot reach outside its folder.
pub(crate) fn file_name(name: &str, what: &str) -> Result<String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if !name.is_empty() && name.len() <= 64 && name.chars().all(allowed) {
        return Ok(format!("{name}.json"));
    }
    let message = format!("{what} name `{name}`: use 1 to 64 letters, digits, `-` or `_`");
    Err(Failure::new(Code::Usage, message))
}

/// The record at `path`, or `None` when there is none.
pub(crate) fn read(path: &Path) -> Result<Option<Record>> {
    match fs::read(path) {
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(|error| Failure::io(path, error)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure::io(path, error)),
    }
}

/// Writes the record through a temporary file, so a reader never sees half of it. Its folder is
/// checked and kept private on every save. A record the file holds already, in a file only this
/// user can read, is left as it is, as most commands change nothing in it.
pub(crate) fn write(path: &Path, record: &Record) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let text = serde_json::to_string(record).map_err(|error| Failure::io(path, error))?;
    if let Some(dir) = path.parent() {
        private::dir(dir)?;
    }
    let private = fs::symlink_metadata(path)
        .is_ok_and(|held| held.is_file() && held.permissions().mode() & 0o777 == 0o600);
    if private && fs::read(path).is_ok_and(|held| held == text.as_bytes()) {
        return Ok(());
    }
    let (partial, mut file) = private::partial(path)?;
    let written = file.write_all(text.as_bytes());
    drop(file);
    if let Err(error) = written.and_then(|()| fs::rename(&partial, path)) {
        fs::remove_file(&partial).ok();
        return Err(Failure::io(path, error));
    }
    Ok(())
}

pub(crate) fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(Failure::io(path, error)),
        _ => Ok(()),
    }
}

/// The names of the records in `dir`, sorted.
pub(crate) fn names(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Failure::io(dir, error)),
    };
    let names = entries.filter_map(|entry| {
        let name = entry.ok()?.file_name().into_string().ok()?;
        name.strip_suffix(".json").map(str::to_owned)
    });
    let mut names: Vec<String> = names.collect();
    names.sort();
    Ok(names)
}
