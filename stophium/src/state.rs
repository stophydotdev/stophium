//! Browser state: the cookies of a browser context plus each origin's localStorage, in
//! Playwright's `storageState` format.

pub(crate) mod cookies;
pub(crate) mod sealed;
pub(crate) mod storage;

use serde::{Deserialize, Serialize};

use crate::browser::tab;
use crate::cdp::Connection;
use crate::failure::Result;
use cookies::Cookie;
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

/// The cookies of the browser context `within`, and the localStorage of each web origin a tab
/// of the browser context `context_id` shows.
pub(crate) fn capture(
    connection: &mut Connection,
    context_id: Option<&str>,
    within: Option<&str>,
) -> Result<State> {
    let cookies = cookies::all(connection, within)?;
    let mut origins: Vec<Origin> = Vec::new();
    for shown in tab::list(connection, context_id)? {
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
) -> Result<Loaded> {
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
    let origins = origins.into_iter().map(str::to_owned).collect();
    let skipped = skipped.into_iter().map(str::to_owned).collect();
    Ok(Loaded {
        cookies: state.cookies.len(),
        origins,
        skipped,
    })
}

/// What [`apply`] loaded: how many cookies, and the origins whose localStorage it wrote or
/// skipped.
pub(crate) struct Loaded {
    pub(crate) cookies: usize,
    pub(crate) origins: Vec<String>,
    pub(crate) skipped: Vec<String>,
}
