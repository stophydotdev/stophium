//! `localStorage` and `sessionStorage`, read and written through DevTools' `DOMStorage`
//! domain, never by running script in the page.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, Output, current_attached};
use crate::failure::{Code, Failure, Result};

/// One storage item. DevTools lists items as `[name, value]` pairs, which read as this too.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Item {
    pub(crate) name: String,
    pub(crate) value: String,
}

/// Which of a page's two storage areas.
#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum Area {
    Local,
    Session,
}

#[derive(clap::Subcommand)]
pub(crate) enum Action {
    /// Print every item, or one item's value.
    Get { key: Option<String> },
    /// Set one item.
    Set { key: String, value: String },
    /// Remove every item.
    Clear,
}

/// One origin's storage area, through the DevTools session `tab` of a tab that shows it.
pub(crate) struct Place<'a> {
    tab: &'a str,
    origin: &'a str,
    area: Area,
}

impl<'a> Place<'a> {
    pub(crate) fn new(tab: &'a str, origin: &'a str, area: Area) -> Self {
        Self { tab, origin, area }
    }

    fn call(&self, connection: &mut Connection, method: &str, params: Value) -> Result<Value> {
        let local = matches!(self.area, Area::Local);
        let id = json!({"securityOrigin": self.origin, "isLocalStorage": local});
        let mut params = params;
        if let Some(fields) = params.as_object_mut() {
            fields.insert("storageId".to_owned(), id);
        }
        connection.call(&format!("DOMStorage.{method}"), params, Some(self.tab))
    }

    pub(crate) fn items(&self, connection: &mut Connection) -> Result<Vec<Item>> {
        let reply = self.call(connection, "getDOMStorageItems", json!({}))?;
        let entries = reply.get("entries").cloned().unwrap_or_default();
        let failed = |error: serde_json::Error| format!("DOMStorage.getDOMStorageItems: {error}");
        serde_json::from_value(entries).map_err(|error| Failure::new(Code::Protocol, failed(error)))
    }

    pub(crate) fn set(&self, connection: &mut Connection, key: &str, value: &str) -> Result<()> {
        let item = json!({"key": key, "value": value});
        self.call(connection, "setDOMStorageItem", item).map(drop)
    }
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

/// `scheme://host[:port]` of an http or https address, with default ports left out.
pub(crate) fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host.strip_suffix(default_port).unwrap_or(host);
    (!host.is_empty()).then(|| format!("{scheme}://{}", host.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::origin_of;

    #[test]
    fn origins_are_scheme_host_and_any_other_port() {
        let origin = |url| origin_of(url);
        let https = Some("https://shop.example".to_owned());
        assert_eq!(origin("https://Shop.Example/a?b#c"), https);
        assert_eq!(origin("https://shop.example:443/"), https);
        let port = origin("http://user:pw@127.0.0.1:8080/x");
        assert_eq!(port.as_deref(), Some("http://127.0.0.1:8080"));
        for other in ["about:blank", "data:text/html,x", "file:///tmp/x"] {
            assert_eq!(origin(other), None);
        }
    }
}
