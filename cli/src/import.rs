//! `state import --from-chrome`: logins from the user's own Chrome, read by a short-lived
//! headless Chrome on a copy of the profile, so the running Chrome is never driven or changed.
//!
//! Chrome encrypts cookies with a key from the OS keychain, which only the browser that wrote
//! them knows how to fetch, so the copy is read by that same browser rather than decrypted here.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use crate::cdp::Connection;
use crate::cookies;
use crate::failure::{Code, Failure, Result};
use crate::identity::{Identity, random_seed};
use crate::launch::{self, Options};
use crate::state::{Origin, State, local_items};
use crate::storage::at_origin;

/// The parts of a profile that hold logins. Nothing that signs the copy in to sync.
const PROFILE_FILES: &[&str] = &[
    "Cookies",
    "Cookies-journal",
    "Network/Cookies",
    "Network/Cookies-journal",
    "Local Storage",
];

/// Keeps the reading browser from reaching the network on its own.
const QUIET: &[&str] = &[
    "--disable-sync",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-extensions",
];

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Read from Google Chrome, the only source so far.
    #[arg(long, required = true)]
    from_chrome: bool,
    /// The profile folder, such as ~/.config/google-chrome/Default. Defaults to Chrome's Default.
    #[arg(long)]
    profile_dir: Option<PathBuf>,
    /// The Chrome binary that wrote the profile. Defaults to Google Chrome's usual place.
    #[arg(long)]
    browser: Option<PathBuf>,
    /// Keep only cookies for this domain and its subdomains. Repeat for more.
    #[arg(long = "domain")]
    domains: Vec<String>,
    /// The state file to write.
    pub(crate) path: PathBuf,
    /// Extra switches for the reading browser, after `--`.
    #[arg(last = true)]
    switches: Vec<String>,
}

/// Copies the profile, reads it with a headless browser, then removes the copy.
pub(crate) fn from_chrome(args: &Args) -> Result<State> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let profile = args
        .profile_dir
        .clone()
        .or_else(|| home.map(|home| home.join(DEFAULT_PROFILE)))
        .ok_or_else(|| Failure::new(Code::Usage, "give --profile-dir"))?;
    let copy = copy_profile(&profile)?;
    let options = Options {
        identity: Identity {
            chrome: Some(
                args.browser
                    .clone()
                    .unwrap_or_else(|| DEFAULT_BROWSER.into()),
            ),
            extra: QUIET
                .iter()
                .map(|&switch| switch.to_owned())
                .chain(args.switches.clone())
                .collect(),
            ..Identity::default()
        },
        user_data_dir: Some(copy.clone()),
        ..Options::default()
    };
    let state = launch::launch_detached(&options)
        .map_err(|error| Failure::new(Code::Launch, error))
        .and_then(|browser| {
            let state = Connection::open(&browser.ws_url)
                .and_then(|mut connection| read(&mut connection, &args.domains));
            launch::stop_group(browser.pid);
            state
        });
    launch::remove_profile(&copy);
    state
}

#[cfg(target_os = "macos")]
const DEFAULT_PROFILE: &str = "Library/Application Support/Google/Chrome/Default";
#[cfg(not(target_os = "macos"))]
const DEFAULT_PROFILE: &str = ".config/google-chrome/Default";
#[cfg(target_os = "macos")]
const DEFAULT_BROWSER: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
#[cfg(not(target_os = "macos"))]
const DEFAULT_BROWSER: &str = "/opt/google/chrome/chrome";

/// The cookies for `domains`, or all of them, and the localStorage of each cookie's https origin.
fn read(connection: &mut Connection, domains: &[String]) -> Result<State> {
    let wanted = |domain: &str| {
        let host = domain.trim_start_matches('.');
        domains.is_empty()
            || domains.iter().any(|wanted| {
                let wanted = wanted.trim_start_matches('.');
                host == wanted || host.ends_with(&format!(".{wanted}"))
            })
    };
    let cookies: Vec<_> = cookies::all(connection)?
        .into_iter()
        .filter(|cookie| cookie.domain.as_deref().is_some_and(wanted))
        .collect();
    let mut origins: Vec<String> = cookies
        .iter()
        .filter_map(|cookie| cookie.domain.as_deref())
        .map(|domain| format!("https://{}", domain.trim_start_matches('.')))
        .collect();
    origins.sort();
    origins.dedup();
    let mut state = State {
        cookies,
        origins: Vec::new(),
    };
    for origin in origins {
        let items = at_origin(connection, &origin, |connection, session| {
            local_items(connection, session, &origin)
        });
        if let Ok(local_storage) = items
            && !local_storage.is_empty()
        {
            state.origins.push(Origin {
                origin,
                local_storage,
            });
        }
    }
    Ok(state)
}

/// A private temporary user data folder holding the profile's login files as `Default`.
fn copy_profile(profile: &Path) -> Result<PathBuf> {
    let failed = |path: &Path, error: io::Error| {
        Failure::new(Code::Io, format!("{}: {error}", path.display()))
    };
    let has_cookies = ["Cookies", "Network/Cookies"]
        .iter()
        .any(|name| profile.join(name).is_file());
    if !has_cookies {
        return Err(Failure::new(
            Code::Usage,
            format!(
                "{}: not a Chrome profile, it has no Cookies file",
                profile.display()
            ),
        ));
    }
    let copy = std::env::temp_dir().join(format!("stophium-import-{:016x}", random_seed()));
    let into = copy.join("Default");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&into)
        .map_err(|error| failed(&into, error))?;
    let local_state = profile.parent().map(|parent| parent.join("Local State"));
    let sources = PROFILE_FILES
        .iter()
        .map(|name| (profile.join(name), into.join(name)))
        .chain(local_state.map(|from| (from, copy.join("Local State"))));
    for (from, to) in sources {
        if let Err(error) = copy_tree(&from, &to) {
            launch::remove_profile(&copy);
            return Err(failed(&from, error));
        }
    }
    Ok(copy)
}

/// Copies a file or a folder of files. A missing source is skipped.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else if from.is_file() {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(from, to)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use serde_json::json;

    use super::{Args, from_chrome};
    use crate::cdp::Connection;
    use crate::cookies::{self, Cookie};
    use crate::identity::{Identity, random_seed};
    use crate::launch::{self, Options};
    use crate::state::{Item, Origin};
    use crate::storage::{Area, Place, at_origin};

    const BASIC_STORE: &str = "--password-store=basic";
    const ORIGIN: &str = "https://stophium.test";

    /// Logs in to two sites in a fresh profile, then closes the browser so it writes them out.
    fn write_profile(chrome: &Path, profile: PathBuf) {
        let writer = Options {
            identity: Identity {
                chrome: Some(chrome.to_owned()),
                extra: vec![BASIC_STORE.to_owned()],
                ..Identity::default()
            },
            user_data_dir: Some(profile),
            ..Options::default()
        };
        let mut browser = launch::launch(&writer, &AtomicBool::new(false)).unwrap();
        let mut connection = Connection::open(&browser.ws_url).unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let cookie = |url: &str, name| Cookie {
            url: Some(url.to_owned()),
            expires: Some(now.as_secs_f64() + 3600.0),
            ..Cookie::new(name, "s3cret")
        };
        let jar = [cookie(ORIGIN, "sid"), cookie("https://other.test/", "x")];
        cookies::put(&mut connection, &jar).unwrap();
        at_origin(&mut connection, ORIGIN, |connection, session| {
            let place = Place {
                session,
                origin: ORIGIN,
                area: Area::Local,
            };
            place.set(connection, "token", "t1")
        })
        .unwrap();
        connection.call("Browser.close", json!({}), None).ok();
        let closing = Instant::now();
        while browser.running() && closing.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn logins_come_from_a_copy_of_a_profile_that_chromium_wrote() {
        let chrome: PathBuf = std::env::var_os("STOPHIUM_CHROME")
            .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests")
            .into();
        let dir = std::env::temp_dir().join(format!("stophium-import-{:016x}", random_seed()));
        write_profile(&chrome, dir.join("chrome"));
        let cookie_file = dir.join("chrome/Default/Cookies");
        let written = std::fs::read(&cookie_file).unwrap();
        let args = Args {
            from_chrome: true,
            profile_dir: Some(dir.join("chrome/Default")),
            browser: Some(chrome),
            domains: vec!["stophium.test".to_owned()],
            path: dir.join("state.json"),
            switches: vec![BASIC_STORE.to_owned()],
        };
        let state = from_chrome(&args).unwrap();
        let names: Vec<_> = state
            .cookies
            .iter()
            .map(|c| (c.name.as_str(), c.value.as_str()))
            .collect();
        assert_eq!(names, [("sid", "s3cret")]);
        let token = Item {
            name: "token".to_owned(),
            value: "t1".to_owned(),
        };
        let origin = Origin {
            origin: ORIGIN.to_owned(),
            local_storage: vec![token],
        };
        assert_eq!(state.origins, [origin]);
        assert_eq!(std::fs::read(&cookie_file).unwrap(), written);
        std::fs::remove_dir_all(dir).ok();
    }
}
