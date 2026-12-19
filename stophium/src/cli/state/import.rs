//! `state import --from-chrome`: logins from the user's own Chrome, read by a short-lived
//! headless Chrome on a copy of the profile, so the running Chrome is never driven or changed.
//!
//! Chrome encrypts cookies with a key from the OS keychain, which only the browser that wrote
//! them knows how to fetch, so the copy is read by that same browser rather than decrypted here.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use crate::browser::identity::{Identity, random_seed};
use crate::browser::launch::{self, Options};
use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};
use crate::state::cookies;
use crate::state::storage::{Area, Place, at_origin};
use crate::state::{Origin, State};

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

#[cfg(target_os = "macos")]
const DEFAULT_PROFILE: &str = "Library/Application Support/Google/Chrome/Default";
#[cfg(not(target_os = "macos"))]
const DEFAULT_PROFILE: &str = ".config/google-chrome/Default";
#[cfg(target_os = "macos")]
const DEFAULT_BROWSER: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
#[cfg(not(target_os = "macos"))]
const DEFAULT_BROWSER: &str = "/opt/google/chrome/chrome";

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

impl Args {
    /// Whether these name the program to run: a browser path, or switches, some of which
    /// name a program Chromium runs.
    pub(crate) fn chooses_program(&self) -> bool {
        self.browser.is_some() || !self.switches.is_empty()
    }
}

/// Copies the profile, reads it with a headless browser, then removes the copy.
pub(crate) fn from_chrome(args: &Args) -> Result<State> {
    let home = std::env::var_os("HOME").map(|home| Path::new(&home).join(DEFAULT_PROFILE));
    let profile = args.profile_dir.clone().or(home);
    let copy =
        copy_profile(&profile.ok_or_else(|| Failure::new(Code::Usage, "give --profile-dir"))?)?;
    let chrome = args
        .browser
        .clone()
        .unwrap_or_else(|| DEFAULT_BROWSER.into());
    let quiet = QUIET.iter().map(|&switch| switch.to_owned());
    let extra = quiet.chain(args.switches.clone()).collect();
    let identity = Identity {
        chrome: Some(chrome),
        extra,
        ..Identity::default()
    };
    let user_data_dir = Some(copy.clone());
    let options = Options {
        identity,
        user_data_dir,
        ..Options::default()
    };
    let browser =
        launch::launch_detached(&options).map_err(|error| Failure::new(Code::Launch, error));
    let state = browser.and_then(|browser| {
        let state = Connection::open(&browser.ws_url);
        let state = state.and_then(|mut connection| read(&mut connection, &args.domains));
        launch::stop_group(browser.pid);
        state
    });
    launch::remove_profile(&copy);
    state
}

/// The cookies for `domains`, or all of them, and the localStorage of each cookie's https origin.
fn read(connection: &mut Connection, domains: &[String]) -> Result<State> {
    let wanted = |domain: &str| {
        let host = domain.trim_start_matches('.');
        let under = |wanted: &String| {
            let wanted = wanted.trim_start_matches('.');
            host == wanted || host.ends_with(&format!(".{wanted}"))
        };
        domains.is_empty() || domains.iter().any(under)
    };
    let mut cookies = cookies::all(connection, None)?;
    cookies.retain(|cookie| cookie.domain.as_deref().is_some_and(wanted));
    let hosts = cookies.iter().filter_map(|cookie| cookie.domain.as_deref());
    let mut hosts: Vec<String> = hosts
        .map(|host| format!("https://{}", host.trim_start_matches('.')))
        .collect();
    hosts.sort();
    hosts.dedup();
    let mut origins = Vec::new();
    for origin in hosts {
        let read = |cdp: &mut Connection, session: &str| {
            Place::new(session, &origin, Area::Local).items(cdp)
        };
        if let Ok(items) = at_origin(connection, None, &origin, read)
            && !items.is_empty()
        {
            origins.push(Origin { origin, items });
        }
    }
    Ok(State { cookies, origins })
}

/// A private temporary user data folder holding the profile's login files as `Default`.
fn copy_profile(profile: &Path) -> Result<PathBuf> {
    if !["Cookies", "Network/Cookies"]
        .iter()
        .any(|name| profile.join(name).is_file())
    {
        let message = format!(
            "{}: not a Chrome profile, it has no Cookies file",
            profile.display()
        );
        return Err(Failure::new(Code::Usage, message));
    }
    let copy = std::env::temp_dir().join(format!("stophium-import-{:016x}", random_seed()));
    let into = copy.join("Default");
    let made = DirBuilder::new().recursive(true).mode(0o700).create(&into);
    made.map_err(|error| Failure::io(&into, error))?;
    let local_state = profile.parent().map(|parent| parent.join("Local State"));
    let files = PROFILE_FILES
        .iter()
        .map(|name| (profile.join(name), into.join(name)));
    for (from, to) in files.chain(local_state.map(|from| (from, copy.join("Local State")))) {
        if let Err(error) = copy_tree(&from, &to) {
            launch::remove_profile(&copy);
            return Err(Failure::io(&from, error));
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
        fs::create_dir_all(to.parent().unwrap_or(to))?;
        fs::copy(from, to)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde_json::json;

    use super::{Args, from_chrome};
    use crate::browser::identity::random_seed;
    use crate::browser::launch;
    use crate::cdp::Connection;
    use crate::cli::testing::options;
    use crate::state::cookies::{self, Cookie};
    use crate::state::storage::{Area, Place, at_origin};
    use crate::state::{Item, Origin};

    const BASIC_STORE: &str = "--password-store=basic";
    const ORIGIN: &str = "https://stophium.test";

    #[test]
    fn logins_come_from_a_copy_of_a_profile_that_chromium_wrote() {
        let dir = std::env::temp_dir().join(format!("stophium-import-{:016x}", random_seed()));
        let mut writer = options();
        writer.identity.extra = vec![BASIC_STORE.to_owned()];
        writer.user_data_dir = Some(dir.join("chrome"));
        let mut browser = launch::launch(&writer, &AtomicBool::new(false)).unwrap();
        let mut connection = Connection::open(&browser.ws_url).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let cookie = |url: &str, name| Cookie {
            url: Some(url.to_owned()),
            expires: Some(now + 3600.0),
            ..Cookie::new(name, "s3cret")
        };
        let jar = [cookie(ORIGIN, "sid"), cookie("https://other.test/", "x")];
        cookies::put(&mut connection, None, &jar).unwrap();
        let write = |cdp: &mut Connection, session: &str| {
            Place::new(session, ORIGIN, Area::Local).set(cdp, "token", "t1")
        };
        at_origin(&mut connection, None, ORIGIN, write).unwrap();
        connection.call("Browser.close", json!({}), None).ok();
        let closed = || (!browser.running()).then_some(());
        crate::poll::until(Duration::from_secs(10), Duration::from_millis(50), closed);

        let cookie_file = dir.join("chrome/Default/Cookies");
        let written = std::fs::read(&cookie_file).unwrap();
        let args = Args {
            from_chrome: true,
            profile_dir: Some(dir.join("chrome/Default")),
            browser: writer.identity.chrome,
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
        assert_eq!(
            state.origins,
            [Origin {
                origin: ORIGIN.to_owned(),
                items: vec![token]
            }]
        );
        assert_eq!(std::fs::read(&cookie_file).unwrap(), written);
        std::fs::remove_dir_all(dir).ok();
    }
}
