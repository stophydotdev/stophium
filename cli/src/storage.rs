//! `localStorage` and `sessionStorage`, read and written through DevTools' `DOMStorage`
//! domain, never by running script in the page.

use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, Output, current};
use crate::failure::{Code, Failure, Result};
use crate::tab::field;

/// How long DevTools may take to show an empty page from an origin.
const BLANK_TIMEOUT: Duration = Duration::from_secs(10);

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

/// One origin's storage area on one attached tab.
pub(crate) struct Place<'a> {
    pub(crate) session: &'a str,
    pub(crate) origin: &'a str,
    pub(crate) area: Area,
}

impl Place<'_> {
    fn call(
        &self,
        connection: &mut Connection,
        method: &str,
        item: Map<String, Value>,
    ) -> Result<Value> {
        let local = matches!(self.area, Area::Local);
        let mut params = item;
        params.insert(
            "storageId".to_owned(),
            json!({"securityOrigin": self.origin, "isLocalStorage": local}),
        );
        connection.call(method, Value::Object(params), Some(self.session))
    }

    pub(crate) fn items(&self, connection: &mut Connection) -> Result<Vec<(String, String)>> {
        let reply = self.call(connection, "DOMStorage.getDOMStorageItems", Map::new())?;
        Ok(reply
            .get("entries")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| match entry.as_array().map(Vec::as_slice) {
                Some([Value::String(key), Value::String(value)]) => {
                    Some((key.clone(), value.clone()))
                }
                _ => None,
            })
            .collect())
    }

    pub(crate) fn set(&self, connection: &mut Connection, key: &str, value: &str) -> Result<()> {
        let item = Map::from_iter([
            ("key".to_owned(), key.into()),
            ("value".to_owned(), value.into()),
        ]);
        self.call(connection, "DOMStorage.setDOMStorageItem", item)?;
        Ok(())
    }

    fn clear(&self, connection: &mut Connection) -> Result<()> {
        self.call(connection, "DOMStorage.clear", Map::new())?;
        Ok(())
    }
}

pub(crate) fn run(context: &Context, area: Area, action: Option<Action>) -> Result<Output> {
    let (mut record, mut connection, chosen) = current(context)?;
    let origin = origin_of(&chosen.url)
        .ok_or_else(|| Failure::new(Code::Usage, "the tab shows no web page: open one first"))?;
    let session = attach(&mut connection, &chosen.id)?;
    let place = Place {
        session: &session,
        origin: &origin,
        area,
    };
    let output = match action.unwrap_or(Action::Get { key: None }) {
        Action::Get { key: None } => {
            let items = place.items(&mut connection)?;
            let text = items.iter().map(|(key, value)| format!("{key}={value}"));
            Output {
                text: text.collect::<Vec<_>>().join("\n"),
                json: Value::Object(items.into_iter().map(|(k, v)| (k, v.into())).collect()),
            }
        }
        Action::Get { key: Some(key) } => {
            let items = place.items(&mut connection)?;
            let value = items
                .into_iter()
                .find(|(name, _)| *name == key)
                .map(|(_, v)| v);
            Output {
                text: value.clone().unwrap_or_default(),
                json: json!({"key": key, "value": value}),
            }
        }
        Action::Set { key, value } => {
            place.set(&mut connection, &key, &value)?;
            Output {
                text: format!("set {key} for {origin}"),
                json: json!({"origin": origin, "set": key}),
            }
        }
        Action::Clear => {
            place.clear(&mut connection)?;
            Output {
                text: format!("cleared {origin}"),
                json: json!({"origin": origin, "cleared": true}),
            }
        }
    };
    record.tab = Some(chosen.id);
    context.store.save(&context.session, &record)?;
    Ok(output)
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

/// A flat DevTools session on a tab, without turning on any events.
pub(crate) fn attach(connection: &mut Connection, target: &str) -> Result<String> {
    let params = json!({"targetId": target, "flatten": true});
    let attached = connection.call("Target.attachToTarget", params, None)?;
    field(&attached, "/sessionId", "Target.attachToTarget")
}

/// Runs `work` on a new tab showing an empty page from `origin`, then closes the tab. DevTools
/// serves the page, so no request reaches the network. `DOMStorage` only reaches origins that a
/// frame shows, which is why loading storage needs this.
pub(crate) fn at_origin<T>(
    connection: &mut Connection,
    origin: &str,
    work: impl FnOnce(&mut Connection, &str) -> Result<T>,
) -> Result<T> {
    let pattern = json!({"patterns": [{"urlPattern": format!("{origin}/*")}]});
    connection.call("Fetch.enable", pattern, None)?;
    let outcome = in_new_tab(connection, origin, work);
    connection.call("Fetch.disable", json!({}), None)?;
    outcome
}

fn in_new_tab<T>(
    connection: &mut Connection,
    origin: &str,
    work: impl FnOnce(&mut Connection, &str) -> Result<T>,
) -> Result<T> {
    let url = format!("{origin}/");
    let created = connection.call("Target.createTarget", json!({"url": url}), None)?;
    let id = field(&created, "/targetId", "Target.createTarget")?;
    let outcome = serve_empty_page(connection, &id).and_then(|session| work(connection, &session));
    connection.call("Target.closeTarget", json!({"targetId": id}), None)?;
    outcome
}

/// Answers the tab's document request with an empty page and waits for it to load. Requests
/// from other tabs that match the pattern go on to the network unchanged.
fn serve_empty_page(connection: &mut Connection, target: &str) -> Result<String> {
    let session = attach(connection, target)?;
    connection.call("Page.enable", json!({}), Some(&session))?;
    loop {
        let paused = connection.wait_for(
            |event| event.method == "Fetch.requestPaused" && event.session.is_none(),
            BLANK_TIMEOUT,
            "an empty page",
        )?;
        let param = |name| paused.params.get(name).and_then(Value::as_str);
        let ours = param("frameId") == Some(target) && param("resourceType") == Some("Document");
        let request = param("requestId");
        if !ours {
            connection.call("Fetch.continueRequest", json!({"requestId": request}), None)?;
            continue;
        }
        let page = json!({
            "requestId": request,
            "responseCode": 200,
            "responseHeaders": [{"name": "Content-Type", "value": "text/html"}],
            "body": "",
        });
        connection.call("Fetch.fulfillRequest", page, None)?;
        break;
    }
    connection.wait_for(
        |event| event.method == "Page.loadEventFired" && event.session.as_deref() == Some(&session),
        BLANK_TIMEOUT,
        "an empty page",
    )?;
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::origin_of;

    #[test]
    fn origins_are_scheme_host_and_any_other_port() {
        let origin = |url| origin_of(url);
        assert_eq!(
            origin("https://Shop.Example/a?b#c").as_deref(),
            Some("https://shop.example")
        );
        assert_eq!(
            origin("https://shop.example:443/").as_deref(),
            Some("https://shop.example")
        );
        assert_eq!(
            origin("http://user:pw@127.0.0.1:8080/x").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(origin("about:blank"), None);
        assert_eq!(origin("data:text/html,x"), None);
        assert_eq!(origin("file:///tmp/x"), None);
    }
}
