use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::browser::launch::{self, Options};
use crate::browser::limit::Limits;
use crate::cdp::Connection;
use crate::cli::allow::Capability;
use crate::cli::carried::Carried;
use crate::failure::{Code, Failure, Result};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) pid: i32,
    pub(crate) ws_url: String,
    pub(crate) profile: PathBuf,
    pub(crate) owns_profile: bool,
    #[serde(default)]
    pub(crate) tab: Option<String>,
    #[serde(default)]
    pub(crate) carried: Carried,
    #[serde(default)]
    pub(crate) allowed: Vec<Capability>,
    #[serde(default)]
    pub(crate) limits: Limits,
    #[serde(default)]
    pub(crate) shared_cache: Option<PathBuf>,
    #[serde(default)]
    pub(crate) context_id: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Store {
    dir: PathBuf,
}

impl Store {
    pub(crate) fn from_env() -> Result<Self> {
        Ok(Self::at(crate::home::cache()?.join("sessions")))
    }

    pub(crate) fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub(crate) fn load(&self, name: &str) -> Result<Option<Record>> {
        read(&self.path(name)?)
    }

    pub(crate) fn save(&self, name: &str, record: &Record) -> Result<()> {
        write(&self.path(name)?, record)
    }

    pub(crate) fn names(&self) -> Result<Vec<String>> {
        names(&self.dir)
    }

    pub(crate) fn contexts(&self, name: &str) -> Result<PathBuf> {
        self.beside(name, "contexts")
    }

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
        let mut connection = Connection::open(&browser.ws_url)?;
        let contexts = connection.call("Target.getBrowserContexts", json!({}), None);
        let default = contexts
            .ok()
            .and_then(|reply| Some(reply.get("defaultBrowserContextId")?.as_str()?.to_owned()));
        let record = Record {
            pid: browser.pid,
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

    /// `Browser.close` comes first because it lets Chromium write cookies and storage to
    /// the profile. Signals alone stop the network service before it flushes them. A browser
    /// that held the shared cache counts as closed once the cache is free for the next one.
    pub(crate) fn close(&self, name: &str) -> Result<bool> {
        crate::cli::recording::end_all(self, name);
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

    pub(crate) fn folder(&self, name: &str) -> Result<PathBuf> {
        self.beside(name, "")
    }

    fn forget(&self, name: &str, record: &Record) -> Result<()> {
        if record.owns_profile {
            launch::remove_profile(&record.profile);
        }
        fs::remove_dir_all(self.folder(name)?).ok();
        fs::remove_dir_all(self.contexts(name)?).ok();
        remove(&self.path(name)?)
    }

    pub(crate) fn beside(&self, name: &str, extension: &str) -> Result<PathBuf> {
        Ok(self.path(name)?.with_extension(extension))
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        Ok(self.dir.join(file_name(name, "session")?))
    }
}

pub(crate) fn file_name(name: &str, what: &str) -> Result<String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if !name.is_empty() && name.len() <= 64 && name.chars().all(allowed) {
        return Ok(format!("{name}.json"));
    }
    let message = format!("{what} name `{name}`: use 1 to 64 letters, digits, `-` or `_`");
    Err(Failure::new(Code::Usage, message))
}

pub(crate) fn read(path: &Path) -> Result<Option<Record>> {
    match fs::read(path) {
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(|error| Failure::io(path, error)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure::io(path, error)),
    }
}

/// Writes the record through a temporary file, so a reader never sees half of it. A record the
/// file holds already is left as it is, as most commands change nothing in it.
pub(crate) fn write(path: &Path, record: &Record) -> Result<()> {
    let text = serde_json::to_string(record).map_err(|error| Failure::io(path, error))?;
    if fs::read(path).is_ok_and(|held| held == text.as_bytes()) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| Failure::io(dir, error))?;
    }
    let partial = path.with_extension(format!("json.{}.partial", std::process::id()));
    fs::write(&partial, text).map_err(|error| Failure::io(&partial, error))?;
    fs::rename(&partial, path).map_err(|error| Failure::io(path, error))
}

pub(crate) fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(Failure::io(path, error)),
        _ => Ok(()),
    }
}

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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Record, Store};
    use crate::failure::Code;

    fn store() -> (Store, std::path::PathBuf) {
        let seed = crate::browser::identity::random_seed();
        let dir = std::env::temp_dir().join(format!("stophium-store-{seed:016x}"));
        (Store::at(dir.clone()), dir)
    }

    #[test]
    fn records_round_trip_list_by_name_and_are_cleared_once_their_browser_is_gone() {
        let (store, dir) = store();
        let ws_url = "ws://127.0.0.1:1/devtools/browser/x".to_owned();
        let tab = Some("ABC".to_owned());
        let record = Record {
            pid: 42,
            ws_url,
            tab,
            ..Record::default()
        };
        assert_eq!(store.load("shop").unwrap(), None);
        store.save("shop", &record).unwrap();
        store.save("a-1", &record).unwrap();
        assert_eq!(store.load("shop").unwrap(), Some(record));
        assert_eq!(store.names().unwrap(), ["a-1", "shop"]);
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr();
        let stale = format!("ws://{}/devtools/browser/x", closed.unwrap());
        let old = Record {
            pid: i32::MAX,
            ws_url: stale,
            ..Record::default()
        };
        store.save("old", &old).unwrap();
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
        let (store, dir) = store();
        let user_data_dir = Some(dir.join("profile"));
        let options = crate::browser::launch::Options {
            user_data_dir,
            ..crate::cli::testing::options()
        };
        let cookie = json!({"cookies": [{
            "name": "kept", "value": "1", "domain": "example.com", "path": "/",
            "expires": 4_102_444_800_i64,
        }]});
        let (_, mut connection, _) = store.open("cookies", &options).unwrap();
        connection.call("Storage.setCookies", cookie, None).unwrap();
        assert!(store.close("cookies").unwrap());
        let (_, mut reopened, started) = store.open("cookies", &options).unwrap();
        assert!(started);
        let cookies = reopened
            .call("Storage.getCookies", json!({}), None)
            .unwrap();
        let names = cookies["cookies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| &c["name"]);
        assert!(names.into_iter().any(|name| name == "kept"), "{cookies}");
        store.close("cookies").unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
