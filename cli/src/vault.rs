//! Saved logins: one sealed file per name, readable by its owner only, never stored in plain.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::failure::{Code, Failure, Result};
use crate::sealed::{self, Key};

/// A saved login. It has no `Debug`, so its secrets cannot reach a log by accident.
#[derive(Serialize, Deserialize)]
pub(crate) struct Login {
    pub(crate) url: String,
    pub(crate) username: String,
    pub(crate) password: String,
    #[serde(default)]
    pub(crate) totp: Option<String>,
    #[serde(default)]
    pub(crate) username_selector: Option<String>,
    #[serde(default)]
    pub(crate) password_selector: Option<String>,
    #[serde(default)]
    pub(crate) submit_selector: Option<String>,
    /// Seconds since 1970.
    pub(crate) saved: u64,
}

/// The folder that holds the saved logins.
pub(crate) struct Vault {
    dir: PathBuf,
}

impl Vault {
    /// `STOPHIUM_HOME/auth`, else `XDG_DATA_HOME/stophium/auth`, else
    /// `~/.local/share/stophium/auth`. Logins are data, not cache, so they live apart from
    /// sessions.
    pub(crate) fn from_env() -> Result<Self> {
        let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        let root = var("STOPHIUM_HOME")
            .map(PathBuf::from)
            .or_else(|| var("XDG_DATA_HOME").map(|data| PathBuf::from(data).join("stophium")))
            .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local/share/stophium")))
            .ok_or_else(|| Failure::new(Code::Io, "set HOME or STOPHIUM_HOME"))?;
        Ok(Self::at(root.join("auth")))
    }

    pub(crate) fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Seals the login under its name, so a file renamed to another name will not open.
    pub(crate) fn save(&self, name: &str, login: &Login, key: &Key) -> Result<()> {
        let path = self.path(name)?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|error| io_failure(&self.dir, &error))?;
        let json = serde_json::to_vec(login).map_err(|error| io_failure(&path, &error))?;
        sealed::write_private(&path, &sealed::seal(key, &purpose(name), &json)?)
    }

    pub(crate) fn load(&self, name: &str, key: &Key) -> Result<Login> {
        let path = self.path(name)?;
        let missing = || Failure::new(Code::NoAuth, format!("no saved login `{name}`"));
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(missing()),
            Err(error) => return Err(io_failure(&path, &error)),
        };
        if !sealed::is_sealed(&bytes) {
            return Err(Failure::new(
                Code::WrongKey,
                format!("{}: not a sealed login", path.display()),
            ));
        }
        let plain = sealed::unseal(Some(key), &purpose(name), bytes)?;
        serde_json::from_slice(&plain)
            .map_err(|_| Failure::new(Code::Io, format!("{}: not a saved login", path.display())))
    }

    /// The names of every saved login, sorted.
    pub(crate) fn names(&self) -> Result<Vec<String>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_failure(&self.dir, &error)),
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

    /// Removes the login. Returns whether there was one.
    pub(crate) fn delete(&self, name: &str) -> Result<bool> {
        let path = self.path(name)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(io_failure(&path, &error)),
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
                format!("login name `{name}`: use 1 to 64 letters, digits, `-` or `_`"),
            ))
        }
    }
}

fn purpose(name: &str) -> String {
    format!("stophium auth {name}")
}

fn io_failure(path: &Path, error: &dyn std::fmt::Display) -> Failure {
    Failure::new(Code::Io, format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::{Login, Vault};
    use crate::failure::Code;
    use crate::identity::random_seed;
    use crate::sealed::Key;

    #[test]
    fn logins_are_sealed_private_and_bound_to_their_name() {
        let dir = std::env::temp_dir().join(format!("stophium-vault-{:016x}", random_seed()));
        let vault = Vault::at(dir.join("auth"));
        let key = Key::from_hex(&"cd".repeat(32)).unwrap();
        let login = Login {
            url: "https://shop.example/login".to_owned(),
            username: "ada".to_owned(),
            password: "pa55word".to_owned(),
            totp: None,
            username_selector: None,
            password_selector: None,
            submit_selector: None,
            saved: 0,
        };
        vault.save("shop", &login, &key).unwrap();
        let file = dir.join("auth/shop.json");
        let bytes = std::fs::read(&file).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("pa55word"));
        let mode = |path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&file), mode(&dir.join("auth"))), (0o600, 0o700));
        assert_eq!(vault.load("shop", &key).unwrap().password, "pa55word");
        assert_eq!(vault.names().unwrap(), ["shop"]);

        std::fs::copy(&file, dir.join("auth/bank.json")).unwrap();
        assert_eq!(vault.load("bank", &key).err().unwrap().code, Code::WrongKey);
        assert_eq!(vault.load("none", &key).err().unwrap().code, Code::NoAuth);
        assert!(vault.delete("shop").unwrap());
        assert!(!vault.delete("shop").unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
