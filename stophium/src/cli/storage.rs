//! `storage`: print, set and clear the tab's `localStorage` or `sessionStorage`.

use serde_json::{Value, json};

use crate::cli::commands::{Context, Output, current_attached};
use crate::failure::{Code, Failure, Result};
pub(crate) use crate::state::storage::Area;
use crate::state::storage::{Place, origin_of};

#[derive(clap::Subcommand)]
pub(crate) enum Action {
    /// Print every item, or one item's value.
    Get { key: Option<String> },
    /// Set one item.
    Set { key: String, value: String },
    /// Remove every item.
    Clear,
}

pub(crate) fn run(context: &Context, area: Area, action: Option<Action>) -> Result<Output> {
    let (mut record, mut connection, chosen, attached) = current_attached(context)?;
    let no_page = || Failure::new(Code::Usage, "the tab shows no web page: open one first");
    let origin = origin_of(&chosen.url).ok_or_else(no_page)?;
    let session = attached.session;
    let place = Place::new(&session, &origin, area);
    let (text, json) = match action.unwrap_or(Action::Get { key: None }) {
        Action::Get { key: None } => {
            let items = place.items(&mut connection)?;
            let lines: Vec<String> = items
                .iter()
                .map(|item| format!("{}={}", item.name, item.value))
                .collect();
            let json = items.into_iter().map(|item| (item.name, item.value.into()));
            (lines.join("\n"), Value::Object(json.collect()))
        }
        Action::Get { key: Some(key) } => {
            let items = place.items(&mut connection)?;
            let value = items
                .into_iter()
                .find(|item| item.name == key)
                .map(|item| item.value);
            (
                value.clone().unwrap_or_default(),
                json!({"key": key, "value": value}),
            )
        }
        Action::Set { key, value } => {
            place.set(&mut connection, &key, &value)?;
            (
                format!("set {key} for {origin}"),
                json!({"origin": origin, "set": key}),
            )
        }
        Action::Clear => {
            place.call(&mut connection, "clear", json!({}))?;
            (
                format!("cleared {origin}"),
                json!({"origin": origin, "cleared": true}),
            )
        }
    };
    context.keep(&mut record, &chosen.id)?;
    Ok(Output { text, json })
}
