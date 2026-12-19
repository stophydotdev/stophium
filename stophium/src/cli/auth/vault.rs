//! Saved logins: one sealed file per name, readable by its owner only, never stored in plain.

use std::fs::{self, DirBuilder};
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::cli::auth::Selectors;
use crate::failure::{Code, Failure, Result};
use crate::state::sealed::{self, Key};

/// A saved login. It has no `Debug`, so its secrets cannot reach a log by accident.
#[derive(Serialize, Deserialize)]
pub(crate) struct Login {
    pub(crate) url: String,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) totp: Option<String>,
    #[serde(flatten)]
    pub(crate) selectors: Selectors,
    /// Seconds since 1970.
    pub(crate) saved: u64,
}

/// The folder that holds the saved logins.
pub(crate) struct Vault(PathBuf);

impl Vault {
    /// The `auth` folder in [`crate::home::data`].
    pub(crate) fn from_env() -> Result<Self> {
        Ok(Self(crate::home::data()?.join("auth")))
    }

    /// Seals the login under its name, so a file renamed to another name will not open.
    pub(crate) fn save(&self, name: &str, login: &Login, key: &Key) -> Result<()> {
        let path = self.path(name)?;
        let made = DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0);
        made.map_err(|error| Failure::io(&self.0, error))?;
        let json = serde_json::to_vec(login).map_err(|error| Failure::io(&path, error))?;
        sealed::write_private(&path, &sealed::seal(key, &purpose(name), &json)?)
    }

    pub(crate) fn load(&self, name: &str, key: &Key) -> Result<Login> {
        let path = self.path(name)?;
        let bytes = match fs::read(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(Failure::new(
                    Code::NoAuth,
                    format!("no saved login `{name}`"),
                ));
            }
            read => read.map_err(|error| Failure::io(&path, error))?,
        };
        let at = |what| format!("{}: {what}", path.display());
        if !sealed::is_sealed(&bytes) {
            return Err(Failure::new(Code::WrongKey, at("not a sealed login")));
        }
        let plain = sealed::unseal(Some(key), &purpose(name), bytes)?;
        serde_json::from_slice(&plain).map_err(|_| Failure::new(Code::Io, at("not a saved login")))
    }

    /// The names of every saved login, sorted.
    pub(crate) fn names(&self) -> Result<Vec<String>> {
        let entries = match fs::read_dir(&self.0) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries.map_err(|error| Failure::io(&self.0, error))?,
        };
        let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
        let mut names: Vec<String> = names
            .filter_map(|name| Some(name.strip_suffix(".json")?.to_owned()))
            .collect();
        names.sort();
        Ok(names)
    }

    /// Removes the login. Returns whether there was one.
    pub(crate) fn delete(&self, name: &str) -> Result<bool> {
        let path = self.path(name)?;
        match fs::remove_file(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            removed => removed
                .map(|()| true)
                .map_err(|error| Failure::io(&path, error)),
        }
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        let allowed = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if (1..=64).contains(&name.len()) && name.chars().all(allowed) {
            return Ok(self.0.join(format!("{name}.json")));
        }
        let message = format!("login name `{name}`: use 1 to 64 letters, digits, `-` or `_`");
        Err(Failure::new(Code::Usage, message))
    }
}

fn purpose(name: &str) -> String {
    format!("stophium auth {name}")
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::{Login, Vault};
    use crate::cli::auth::Selectors;
    use crate::failure::Code;
    use crate::state::sealed::Key;

    /// A login `next-core` saved as `shop` with the key `cd` repeated, before `Login` kept its
    /// selectors in [`Selectors`].
    const SAVED_BY_NEXT_CORE: &str = r#"{"sealed":"stophium.sealed.v1","nonce":"vxlcyI9xfqkkDSRVyNpA/oC+1+Ykq1qh","data":"zod5YJW/AzIgLsuz8sYp2187+AA1DdXeLkEtyNvQPrgY6maiKWW9l4B4DyPBFcmuwVQVRBk30X4czAI+8RGzcJwCPtVSXCYDzBpR4w6elGmJNVJJ6NVCGXEjW788UFI0sp+F2Cq6/gXuLY+eTDUwyyoUJRENmuwlxfqhNBHWWujDNsODZvvk+gUBxVNbxFSQM3VqMh0uE5U++OWXNB5FCzRrWyYVjvctXKWqq7FRkS68In3WZdsfnzhUUlCXrFsd5Xj96SLp3kETU4w3pZJbD7nwVleLKksMYJBh00dhUdKv/hDWhA=="}"#;

    #[test]
    fn logins_are_sealed_private_and_bound_to_their_name() {
        let seed = crate::browser::identity::random_seed();
        let dir = std::env::temp_dir().join(format!("stophium-vault-{seed:016x}"));
        let vault = Vault(dir.join("auth"));
        let key = Key::from_hex(&"cd".repeat(32)).unwrap();
        let login = Login {
            url: "https://shop.example/login".to_owned(),
            username: "ada".to_owned(),
            password: "pa55word".to_owned(),
            totp: None,
            selectors: Selectors::default(),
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

        std::fs::write(&file, SAVED_BY_NEXT_CORE).unwrap();
        let old = vault.load("shop", &key).unwrap();
        assert_eq!(
            (old.url.as_str(), old.username.as_str()),
            ("https://shop.example/login", "ada")
        );
        assert_eq!(
            (old.password.as_str(), old.saved),
            ("pa55word", 1_700_000_000)
        );
        assert_eq!(old.totp.as_deref(), Some("JBSWY3DPEHPK3PXP"));
        let Selectors {
            username_selector,
            password_selector,
            submit_selector,
        } = old.selectors;
        assert_eq!(username_selector.as_deref(), Some("#user"));
        assert_eq!(password_selector, None);
        assert_eq!(submit_selector.as_deref(), Some("button[type=submit]"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
