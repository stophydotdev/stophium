//! Session state: the browser's cookies plus each origin's localStorage, moved between a
//! browser and a state file. The format is Playwright's `storageState`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, Output, running};
use crate::cookies::{self, Cookie};
use crate::failure::Result;
use crate::import;
use crate::launch::Options;
use crate::state_file;
use crate::storage::{Area, Place, at_origin, attach, origin_of};
use crate::tab;

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct State {
    pub(crate) cookies: Vec<Cookie>,
    #[serde(default)]
    pub(crate) origins: Vec<Origin>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Origin {
    pub(crate) origin: String,
    pub(crate) local_storage: Vec<Item>,
}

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
    match action {
        Action::Save { path } => {
            let (_, mut connection) = running(context)?;
            state_file::save(&path, &capture(&mut connection)?)
        }
        Action::Load { path } => {
            let state = state_file::read(&path)?;
            let (_, mut connection) = running(context)?;
            let loaded = apply(&mut connection, &state)?;
            Ok(Output {
                text: loaded.text(),
                json: loaded.json(),
            })
        }
        Action::Import(args) => state_file::save(&args.path, &import::from_chrome(&args)?),
    }
}

/// `open --state`: loads the file into the browser this command starts, then runs `open`,
/// the `open` command itself.
pub(crate) fn open(
    context: &Context,
    options: &Options,
    path: &Path,
    open: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let state = state_file::read(path)?;
    open_with(context, options, &state, open)
}

fn open_with(
    context: &Context,
    options: &Options,
    state: &State,
    open: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let (record, mut connection, started) = context.store.open(&context.session, options)?;
    let loaded = if started {
        Some(apply(&mut connection, state)?)
    } else {
        None
    };
    drop(connection);
    let mut output = open()?;
    if started && options.shared_cache.is_some() {
        crate::launch::mention_cache(&mut output, record.shared_cache.is_some());
    }
    let (line, report) = loaded.map_or_else(
        || {
            let line = "state not loaded: the browser was already running";
            (line.to_owned(), Value::Null)
        },
        |loaded| (loaded.text(), loaded.json()),
    );
    output.text = format!("{}\n{line}", output.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("started".to_owned(), started.into());
        fields.insert("state".to_owned(), report);
    }
    Ok(output)
}

/// Every cookie, and the localStorage of each web origin an open tab shows.
pub(crate) fn capture(connection: &mut Connection) -> Result<State> {
    let mut state = State {
        cookies: cookies::all(connection)?,
        origins: Vec::new(),
    };
    for shown in tab::list(connection)? {
        let Some(origin) = origin_of(&shown.url) else {
            continue;
        };
        if state.origins.iter().any(|known| known.origin == origin) {
            continue;
        }
        let session = attach(connection, &shown.id)?;
        let items = local_items(connection, &session, &origin)?;
        if !items.is_empty() {
            state.origins.push(Origin {
                origin,
                local_storage: items,
            });
        }
    }
    Ok(state)
}

pub(crate) fn local_items(
    connection: &mut Connection,
    session: &str,
    origin: &str,
) -> Result<Vec<Item>> {
    let place = Place {
        session,
        origin,
        area: Area::Local,
    };
    let items = place.items(connection)?;
    Ok(items
        .into_iter()
        .map(|(name, value)| Item { name, value })
        .collect())
}

/// What [`apply`] loaded, and the origins whose storage it could not reach.
pub(crate) struct Loaded {
    cookies: usize,
    origins: Vec<String>,
    skipped: Vec<String>,
}

impl Loaded {
    fn text(&self) -> String {
        let mut text = format!(
            "loaded {} cookies and localStorage for {} origins",
            self.cookies,
            self.origins.len()
        );
        if !self.skipped.is_empty() {
            text = format!("{text}\nskipped origins: {}", self.skipped.join(", "));
        }
        text
    }

    fn json(&self) -> Value {
        json!({"cookies": self.cookies, "origins": self.origins, "skippedOrigins": self.skipped})
    }
}

/// Sets every cookie, then writes each origin's localStorage on an empty page from that
/// origin. An origin that is not http or https, or whose page fails, is skipped.
pub(crate) fn apply(connection: &mut Connection, state: &State) -> Result<Loaded> {
    if !state.cookies.is_empty() {
        cookies::put(connection, &state.cookies)?;
    }
    let mut loaded = Loaded {
        cookies: state.cookies.len(),
        origins: Vec::new(),
        skipped: Vec::new(),
    };
    for saved in &state.origins {
        let origin = saved.origin.as_str();
        let written = origin_of(origin).as_deref() == Some(origin)
            && at_origin(connection, origin, |connection, session| {
                let place = Place {
                    session,
                    origin,
                    area: Area::Local,
                };
                saved
                    .local_storage
                    .iter()
                    .try_for_each(|item| place.set(connection, &item.name, &item.value))
            })
            .is_ok();
        let list = if written {
            &mut loaded.origins
        } else {
            &mut loaded.skipped
        };
        list.push(origin.to_owned());
    }
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::{Item, Origin, capture, local_items, open_with};
    use crate::commands::{self, Context, close, running};
    use crate::cookies::{self, Cookie};
    use crate::identity::{Identity, random_seed};
    use crate::launch::Options;
    use crate::sealed::{self, Key};
    use crate::session::Store;
    use crate::state_file::{decode, write};
    use crate::storage::{Area, Place, at_origin};

    const ORIGIN: &str = "https://stophium.test";

    fn options() -> Options {
        let chrome = std::env::var_os("STOPHIUM_CHROME")
            .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
        Options {
            identity: Identity {
                chrome: Some(chrome.into()),
                ..Identity::default()
            },
            ..Options::default()
        }
    }

    #[test]
    fn sealed_state_survives_a_new_browser_and_reports_origins_it_skips() {
        let dir = std::env::temp_dir().join(format!("stophium-state-{:016x}", random_seed()));
        let context = Context {
            store: Store::at(dir.join("sessions")),
            session: "state".to_owned(),
            within: None,
            tab: None,
            held: None,
            capture: Vec::new(),
            budget: std::rc::Rc::default(),
        };
        let key = Key::from_hex(&"ab".repeat(32)).unwrap();
        commands::open(&context, "about:blank", &options(), Duration::ZERO).unwrap();
        let (_, mut first) = running(&context).unwrap();
        let sid = Cookie {
            url: Some(format!("{ORIGIN}/")),
            ..Cookie::new("sid", "s3cret")
        };
        cookies::put(&mut first, &[sid]).unwrap();
        let captured = at_origin(&mut first, ORIGIN, |connection, session| {
            let place = Place {
                session,
                origin: ORIGIN,
                area: Area::Local,
            };
            place.set(connection, "token", "t1")?;
            capture(connection)
        })
        .unwrap();
        let token = vec![Item {
            name: "token".to_owned(),
            value: "t1".to_owned(),
        }];
        assert_eq!(captured.origins[0].local_storage, token);
        let file = dir.join("state.json");
        write(&file, &captured, Some(&key)).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        assert!(sealed::is_sealed(&bytes));
        assert!(!String::from_utf8_lossy(&bytes).contains("s3cret"));
        drop(first);
        close(&context).unwrap();

        let mut loaded = decode(bytes, Some(&key)).unwrap();
        loaded.origins.push(Origin {
            origin: "null".to_owned(),
            local_storage: Vec::new(),
        });
        let blank = || commands::open(&context, "about:blank", &options(), Duration::ZERO);
        let opened = open_with(&context, &options(), &loaded, blank).unwrap();
        assert_eq!(opened.json["started"], true);
        assert_eq!(opened.json["state"]["origins"], json!([ORIGIN]));
        assert_eq!(opened.json["state"]["skippedOrigins"], json!(["null"]));
        let (_, mut second) = running(&context).unwrap();
        let jar = cookies::all(&mut second).unwrap();
        assert!(jar.iter().any(|c| c.name == "sid" && c.value == "s3cret"));
        let items = at_origin(&mut second, ORIGIN, |connection, session| {
            local_items(connection, session, ORIGIN)
        });
        assert_eq!(items.unwrap(), token);
        close(&context).unwrap();
        std::fs::remove_dir_all(dir).ok();
    }
}
