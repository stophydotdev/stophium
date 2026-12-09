//! Named sessions: one browser each, found again by later commands through a small file.
//!
//! There is no daemon. The browser itself keeps running; each command reads the session's
//! file, connects to the browser's DevTools address, does its job and exits.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::allow::Capability;
use crate::carried::Carried;
use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};
use crate::input::Pace;
use crate::launch::{self, Detached, Options};
use crate::limit::Limits;

/// What a later command needs to reach a session's browser and clean up after it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) pid: i32,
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
    /// How fast `--pace` made this session's clicks and typing.
    #[serde(default)]
    pub(crate) pace: Pace,
    /// What `--limit` lets each command spend.
    #[serde(default)]
    pub(crate) limits: Limits,
    /// The shared HTTP cache the browser holds, if it got it.
    #[serde(default)]
    pub(crate) shared_cache: Option<PathBuf>,
}

/// The folder that holds one file per session.
#[derive(Clone)]
pub(crate) struct Store {
    dir: PathBuf,
}

impl Store {
    /// The `sessions` folder in [`home`].
    pub(crate) fn from_env() -> Result<Self> {
        Ok(Self::at(home()?.join("sessions")))
    }

    pub(crate) fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The session's record, or `None` when it has none.
    pub(crate) fn load(&self, name: &str) -> Result<Option<Record>> {
        let path = self.path(name)?;
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|error| io_failure(&path, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_failure(&path, error)),
        }
    }

    /// Writes the record through a temporary file, so a reader never sees half of it.
    pub(crate) fn save(&self, name: &str, record: &Record) -> Result<()> {
        let path = self.path(name)?;
        fs::create_dir_all(&self.dir).map_err(|error| io_failure(&self.dir, error))?;
        let text = serde_json::to_string(record).map_err(|error| io_failure(&path, error))?;
        let partial = path.with_extension(format!("json.{}.partial", std::process::id()));
        fs::write(&partial, text).map_err(|error| io_failure(&partial, error))?;
        fs::rename(&partial, &path).map_err(|error| io_failure(&path, error))
    }

    /// The names of every session with a record, sorted.
    pub(crate) fn names(&self) -> Result<Vec<String>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_failure(&self.dir, error)),
        };
        let mut names: Vec<String> = entries
            .filter_map(|entry| {
                let name = entry.ok()?.file_name().into_string().ok()?;
                name.strip_suffix(".json").map(str::to_owned)
            })
            .collect();
        names.sort();
        Ok(names)
    }

    /// The running browser for `name`, after clearing a record whose browser is gone.
    pub(crate) fn running(&self, name: &str) -> Result<Option<(Record, Connection)>> {
        let Some(record) = self.load(name)? else {
            return Ok(None);
        };
        if let Ok(connection) = Connection::open(&record.ws_url) {
            return Ok(Some((record, connection)));
        }
        self.forget(name, &record)?;
        Ok(None)
    }

    /// The session's browser, started with `options` when it is not running yet. The flag
    /// says whether this call started it.
    pub(crate) fn open(&self, name: &str, options: &Options) -> Result<(Record, Connection, bool)> {
        if let Some((record, connection)) = self.running(name)? {
            return Ok((record, connection, false));
        }
        let Detached {
            pid,
            profile,
            owns_profile,
            ws_url,
            shared_cache,
        } = launch::launch_detached(options).map_err(|error| Failure::new(Code::Launch, error))?;
        let record = Record {
            pid,
            ws_url,
            profile,
            owns_profile,
            tab: None,
            carried: Carried::default(),
            allowed: options.allowed.clone(),
            pace: options.pace,
            limits: options.limits,
            shared_cache,
        };
        let connection = Connection::open(&record.ws_url)?;
        self.save(name, &record)?;
        Ok((record, connection, true))
    }

    /// Stops the session's browser and removes its record and any profile it made. Returns
    /// whether there was a session to close.
    ///
    /// `Browser.close` comes first because it lets Chromium write cookies and storage to
    /// the profile. Signals alone stop the network service before it flushes them. A browser
    /// that held the shared cache counts as closed once the cache is free for the next one.
    pub(crate) fn close(&self, name: &str) -> Result<bool> {
        let Some(record) = self.load(name)? else {
            return Ok(false);
        };
        if let Ok(mut connection) = Connection::open(&record.ws_url) {
            connection.call("Browser.close", json!({}), None).ok();
        }
        launch::stop_group(record.pid);
        if let Some(cache) = &record.shared_cache {
            launch::wait_free(cache);
        }
        self.forget(name, &record)?;
        Ok(true)
    }

    fn forget(&self, name: &str, record: &Record) -> Result<()> {
        if record.owns_profile {
            launch::remove_profile(&record.profile);
        }
        let path = self.path(name)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_failure(&path, error)),
        }
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        let valid = !name.is_empty()
            && name.len() <= 64
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if valid {
            Ok(self.dir.join(format!("{name}.json")))
        } else {
            Err(Failure::new(
                Code::Usage,
                format!("session name `{name}`: use 1 to 64 letters, digits, `-` or `_`"),
            ))
        }
    }
}

/// Where stophium keeps its files: `STOPHIUM_HOME`, else `XDG_CACHE_HOME/stophium`, else
/// `~/.cache/stophium`.
pub(crate) fn home() -> Result<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    var("STOPHIUM_HOME")
        .map(PathBuf::from)
        .or_else(|| var("XDG_CACHE_HOME").map(|cache| PathBuf::from(cache).join("stophium")))
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".cache/stophium")))
        .ok_or_else(|| Failure::new(Code::Io, "set HOME or STOPHIUM_HOME"))
}

fn io_failure(path: &Path, error: impl std::fmt::Display) -> Failure {
    Failure::new(Code::Io, format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Limits, Pace, Record, Store};
    use crate::carried::Carried;
    use crate::failure::Code;

    fn store() -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "stophium-store-{:016x}",
            crate::identity::random_seed()
        ));
        (Store::at(dir.clone()), dir)
    }

    #[test]
    fn records_round_trip_and_list_by_name() {
        let (store, dir) = store();
        let record = Record {
            pid: 42,
            ws_url: "ws://127.0.0.1:1/devtools/browser/x".to_owned(),
            profile: PathBuf::from("/nonexistent/profile"),
            owns_profile: false,
            tab: Some("ABC".to_owned()),
            carried: Carried::default(),
            allowed: Vec::new(),
            pace: Pace::Human,
            limits: Limits::default(),
            shared_cache: None,
        };
        assert_eq!(store.load("shop").unwrap(), None);
        store.save("shop", &record).unwrap();
        store.save("a-1", &record).unwrap();
        assert_eq!(store.load("shop").unwrap(), Some(record));
        assert_eq!(store.names().unwrap(), ["a-1", "shop"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_record_whose_browser_is_gone_is_cleared() {
        let (store, dir) = store();
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let record = Record {
            pid: i32::MAX,
            ws_url: format!("ws://{closed}/devtools/browser/x"),
            profile: dir.join("profile"),
            owns_profile: false,
            tab: None,
            carried: Carried::default(),
            allowed: Vec::new(),
            pace: Pace::Human,
            limits: Limits::default(),
            shared_cache: None,
        };
        store.save("old", &record).unwrap();
        assert!(store.running("old").unwrap().is_none());
        assert_eq!(store.load("old").unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_that_could_escape_the_folder_are_refused() {
        let (store, _) = store();
        for name in ["", "../x", "a/b", "a.json", &"x".repeat(65)] {
            assert_eq!(store.load(name).unwrap_err().code, Code::Usage, "{name}");
        }
    }

    #[test]
    fn closing_keeps_cookies_set_just_before_it() {
        let Some(chrome) = std::env::var_os("STOPHIUM_CHROME") else {
            panic!("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
        };
        let (store, dir) = store();
        let options = crate::launch::Options {
            identity: crate::identity::Identity {
                chrome: chrome.into(),
                ..crate::identity::Identity::default()
            },
            user_data_dir: Some(dir.join("profile")),
            ..crate::launch::Options::default()
        };
        let cookie = serde_json::json!({"cookies": [{
            "name": "kept", "value": "1", "domain": "example.com", "path": "/",
            "expires": 4_102_444_800_i64,
        }]});
        let (_, mut connection, _) = store.open("cookies", &options).unwrap();
        connection.call("Storage.setCookies", cookie, None).unwrap();
        assert!(store.close("cookies").unwrap());
        let (_, mut reopened, started) = store.open("cookies", &options).unwrap();
        assert!(started);
        let cookies = reopened
            .call("Storage.getCookies", serde_json::json!({}), None)
            .unwrap();
        assert!(
            cookies["cookies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == "kept"),
            "{cookies}"
        );
        store.close("cookies").unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
