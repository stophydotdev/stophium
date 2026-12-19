//! Session state: the cookies of the command's browser context plus each origin's
//! localStorage, moved between a browser and a state file. The format is Playwright's
//! `storageState`. State files are plain JSON, or sealed when a key is available, and readable
//! by their owner only either way.

pub(crate) mod cookies;
mod import;
pub(crate) mod sealed;
pub(crate) mod storage;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::browser::launch::{self, Options};
use crate::browser::tab;
use crate::cdp::Connection;
use crate::cli::commands::{Context, Output, running};
use crate::cli::session::Record;
use crate::failure::{Code, Failure, Result};
use cookies::{Cookie, within};
use sealed::Key;
use storage::{Area, Place, at_origin, origin_of};

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct State {
    pub(crate) cookies: Vec<Cookie>,
    #[serde(default)]
    pub(crate) origins: Vec<Origin>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Origin {
    pub(crate) origin: String,
    #[serde(rename = "localStorage")]
    pub(crate) items: Vec<Item>,
}

/// One storage item. DevTools lists items as `[name, value]` pairs, which read as this too.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Item {
    pub(crate) name: String,
    pub(crate) value: String,
}

#[derive(clap::Subcommand)]
pub(crate) enum Action {
    /// Save the cookies, and the localStorage of every origin a tab shows, to a file.
    Save { path: PathBuf },
    /// Load cookies and localStorage from a file into the session's browser.
    Load { path: PathBuf },
    /// Copy logins from your own Chrome into a state file, without driving that Chrome.
    Import(import::Args),
}

pub(crate) fn run(context: &Context, action: Action) -> Result<Output> {
    let (path, state) = match action {
        Action::Save { path } => {
            let (record, mut connection) = running(context)?;
            (
                path,
                capture(&mut connection, &record, within(context, &record))?,
            )
        }
        Action::Load { path } => {
            let state = read(&path, sealed::key)?;
            let (record, mut connection) = running(context)?;
            return apply(&mut connection, within(context, &record), &state);
        }
        Action::Import(args) => (args.path.clone(), import::from_chrome(&args)?),
    };
    save(&path, &state, sealed::key()?.as_ref())
}

/// `open --state`: loads the file into the browser this command starts, then runs `open`,
/// the `open` command itself.
pub(crate) fn open(
    context: &Context,
    options: &Options,
    path: &Path,
    open: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let state = read(path, sealed::key)?;
    let (record, mut connection, started) = context.store.open(&context.session, options)?;
    let loaded = started
        .then(|| apply(&mut connection, None, &state))
        .transpose()?;
    drop(connection);
    let mut output = open()?;
    if started && options.shared_cache.is_some() {
        launch::mention_cache(&mut output, record.shared_cache.is_some());
    }
    let text = "state not loaded: the browser was already running".to_owned();
    let loaded = loaded.unwrap_or(Output {
        text,
        json: Value::Null,
    });
    output.text = format!("{}\n{}", output.text, loaded.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("started".to_owned(), started.into());
        fields.insert("state".to_owned(), loaded.json);
    }
    Ok(output)
}

/// The cookies of the browser context `within`, and the localStorage of each web origin a tab
/// of the record's context shows.
pub(crate) fn capture(
    connection: &mut Connection,
    record: &Record,
    within: Option<&str>,
) -> Result<State> {
    let cookies = cookies::all(connection, within)?;
    let mut origins: Vec<Origin> = Vec::new();
    for shown in tab::list(connection, record.context_id.as_deref())? {
        let new = |origin: &String| origins.iter().all(|known| known.origin != *origin);
        let Some(origin) = origin_of(&shown.url).filter(new) else {
            continue;
        };
        let session = connection.attach(&shown.id)?;
        let items = Place::new(&session, &origin, Area::Local).items(connection)?;
        if !items.is_empty() {
            origins.push(Origin { origin, items });
        }
    }
    Ok(State { cookies, origins })
}

/// Sets every cookie in the browser context `within`, then writes each origin's localStorage
/// on an empty page from that origin. An origin that is not http or https, or whose page
/// fails, is skipped.
pub(crate) fn apply(
    connection: &mut Connection,
    within: Option<&str>,
    state: &State,
) -> Result<Output> {
    if !state.cookies.is_empty() {
        cookies::put(connection, within, &state.cookies)?;
    }
    let (mut origins, mut skipped) = (Vec::new(), Vec::new());
    for saved in &state.origins {
        let origin = saved.origin.as_str();
        let write = |cdp: &mut Connection, session: &str| {
            let place = Place::new(session, origin, Area::Local);
            let mut items = saved.items.iter();
            items.try_for_each(|item| place.set(cdp, &item.name, &item.value))
        };
        let web = origin_of(origin).as_deref() == Some(origin);
        if web && at_origin(connection, within, origin, write).is_ok() {
            origins.push(origin);
        } else {
            skipped.push(origin);
        }
    }
    let cookies = state.cookies.len();
    let mut text = format!(
        "loaded {cookies} cookies and localStorage for {} origins",
        origins.len()
    );
    if !skipped.is_empty() {
        text = format!("{text}\nskipped origins: {}", skipped.join(", "));
    }
    let json = json!({"cookies": cookies, "origins": origins, "skippedOrigins": skipped});
    Ok(Output { text, json })
}

/// Authenticated with every sealed state file, so no other sealed file opens as one.
const PURPOSE: &str = "stophium state";

/// Reads a state file, sealed or plain. `key` is asked for only when the file is sealed.
fn read(path: &Path, key: impl FnOnce() -> Result<Option<Key>>) -> Result<State> {
    let bytes = std::fs::read(path).map_err(|error| Failure::io(path, error))?;
    let key = sealed::is_sealed(&bytes).then(key).transpose()?.flatten();
    let state = sealed::unseal(key.as_ref(), PURPOSE, bytes).and_then(|plain| {
        serde_json::from_slice(&plain).map_err(|error| {
            let at = format!("line {}, column {}", error.line(), error.column());
            Failure::new(Code::Usage, format!("not a state file ({at})"))
        })
    });
    let at_path = |failure: Failure| format!("{}: {}", path.display(), failure.message);
    state.map_err(|failure| Failure::new(failure.code, at_path(failure)))
}

/// Writes the state, sealed with `key` when there is one, and describes what it wrote.
fn save(path: &Path, state: &State, key: Option<&Key>) -> Result<Output> {
    let plain = serde_json::to_vec(state).map_err(|error| Failure::io(path, error))?;
    let bytes = match key {
        Some(key) => sealed::seal(key, PURPOSE, &plain)?,
        None => plain,
    };
    sealed::write_private(path, &bytes)?;
    let origins: Vec<&str> = state
        .origins
        .iter()
        .map(|saved| saved.origin.as_str())
        .collect();
    let how = key.map_or(
        "not encrypted: set STOPHIUM_KEY to encrypt state files",
        |_| "encrypted",
    );
    let (cookies, count, shown) = (state.cookies.len(), origins.len(), path.display());
    let text =
        format!("saved {cookies} cookies and localStorage for {count} origins to {shown} ({how})");
    let json =
        json!({"path": path, "cookies": cookies, "origins": origins, "encrypted": key.is_some()});
    Ok(Output { text, json })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Item, Origin, apply, capture, read, save};
    use crate::cli::commands::{Context, running};
    use crate::cli::testing::{Session, run, serve};
    use crate::state::cookies::within;
    use crate::state::sealed::{self, Key};

    fn cookie_names(context: &Context) -> Vec<Value> {
        let jar = run(context, &["cookies", "get"]).unwrap().json;
        jar.as_array()
            .unwrap()
            .iter()
            .map(|cookie| cookie["name"].clone())
            .collect()
    }

    #[test]
    fn cookies_and_state_follow_the_context_and_reach_a_new_browser() {
        let site = format!(
            "http://127.0.0.1:{}",
            serve(|_, _| "<p>site</p>".to_owned())
        );
        let session = Session::open("<p>default</p>");
        let named = |name: &str| Context {
            within: Some(name.to_owned()),
            ..session.command()
        };
        let (default, a, b) = (session.command(), named("a"), named("b"));
        run(&default, &["context", "new", "a"]).unwrap();
        run(&default, &["context", "new", "b"]).unwrap();
        run(&a, &["open", &site]).unwrap();
        run(&a, &["cookies", "set", "sid", "s3cret"]).unwrap();
        run(&a, &["storage", "local", "set", "token", "t1"]).unwrap();
        let sid = vec![json!("sid")];
        assert_eq!([cookie_names(&a), cookie_names(&b)], [sid.clone(), vec![]]);
        assert_eq!(cookie_names(&default), Vec::<Value>::new());

        let (a_record, mut a_cdp) = running(&a).unwrap();
        let state = capture(&mut a_cdp, &a_record, within(&a, &a_record)).unwrap();
        let token = Item {
            name: "token".to_owned(),
            value: "t1".to_owned(),
        };
        let origin = Origin {
            origin: site.clone(),
            items: vec![token],
        };
        assert_eq!(state.origins, [origin]);
        let key = || Key::from_hex(&"ab".repeat(32));
        let seed = crate::browser::identity::random_seed();
        let file = std::env::temp_dir().join(format!("stophium-state-{seed:016x}.json"));
        save(&file, &state, key().as_ref()).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        assert!(sealed::is_sealed(&bytes) && !String::from_utf8_lossy(&bytes).contains("s3cret"));

        let mut loaded = read(&file, || Ok(key())).unwrap();
        let (b_record, mut b_cdp) = running(&b).unwrap();
        apply(&mut b_cdp, within(&b, &b_record), &loaded).unwrap();
        run(&a, &["cookies", "clear"]).unwrap();
        assert_eq!([cookie_names(&a), cookie_names(&b)], [vec![], sid.clone()]);
        run(&b, &["open", &site]).unwrap();
        assert_eq!(
            run(&b, &["storage", "local", "get", "token"]).unwrap().text,
            "t1"
        );

        run(&default, &["close"]).unwrap();
        let null = Origin {
            origin: "null".to_owned(),
            items: Vec::new(),
        };
        loaded.origins.push(null);
        save(&file, &loaded, None).unwrap();
        let path = file.to_string_lossy();
        let opened = run(&default, &["open", "--state", &path, &site]).unwrap();
        let report = json!({"cookies": 1, "origins": [site], "skippedOrigins": ["null"]});
        assert_eq!(
            (&opened.json["started"], &opened.json["state"]),
            (&json!(true), &report)
        );
        assert_eq!(cookie_names(&default), sid);
        assert_eq!(
            run(&default, &["storage", "local", "get", "token"])
                .unwrap()
                .text,
            "t1"
        );
        std::fs::remove_file(file).ok();
    }
}
