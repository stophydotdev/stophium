//! The `cookies` command: print, set and clear the cookies of the command's browser context
//! through DevTools.

mod input;

use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, Output, current};
use crate::failure::{Code, Failure, Result};
use crate::session::Record;
use crate::storage::origin_of;

/// A cookie as DevTools reports and accepts it, and as state files keep it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Cookie {
    pub(crate) name: String,
    pub(crate) value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    /// Seconds since 1970; -1 or absent for a cookie that ends with the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expires: Option<f64>,
    #[serde(default)]
    pub(crate) http_only: bool,
    #[serde(default)]
    pub(crate) secure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) same_site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) partition_key: Option<Value>,
}

impl Cookie {
    pub(crate) fn new(name: &str, value: &str) -> Self {
        let (name, value) = (name.to_owned(), value.to_owned());
        Self {
            name,
            value,
            ..Self::default()
        }
    }
}

#[derive(clap::Subcommand)]
pub(crate) enum Action {
    /// Print every cookie in the session's browser.
    Get,
    /// Set one cookie, or every cookie in a file with --curl.
    Set(Set),
    /// Remove every cookie.
    Clear,
}

#[derive(clap::Args)]
pub(crate) struct Set {
    #[arg(required_unless_present = "curl", requires = "value")]
    name: Option<String>,
    value: Option<String>,
    /// A file of cookies: a JSON list, a Cookie header, or DevTools' "Copy as cURL". `-` reads stdin.
    #[arg(long, conflicts_with = "name")]
    curl: Option<PathBuf>,
    /// The address the cookies belong to. Defaults to the cURL command's address, then the tab's.
    #[arg(long)]
    url: Option<String>,
    /// The domain the cookies belong to instead, such as `.example.com` for every subdomain.
    #[arg(long, conflicts_with = "url")]
    domain: Option<String>,
    /// The path the cookies apply under.
    #[arg(long, default_value = "/")]
    path: String,
    #[arg(long)]
    http_only: bool,
    #[arg(long)]
    secure: bool,
    #[arg(long, value_parser = ["Strict", "Lax", "None"])]
    same_site: Option<String>,
    /// When the cookies expire, in seconds since 1970. They end with the session otherwise.
    #[arg(long)]
    expires: Option<f64>,
}

impl Set {
    /// Whether it reads its cookies from stdin, as `--curl -` does.
    pub(crate) fn reads_stdin(&self) -> bool {
        self.curl.as_deref() == Some(Path::new("-"))
    }
}

pub(crate) fn run(context: &Context, action: Option<Action>) -> Result<Output> {
    let (record, mut connection, chosen) = current(context)?;
    let within = within(context, &record);
    let (text, json) = match action.unwrap_or(Action::Get) {
        Action::Get => {
            let cookies = all(&mut connection, within)?;
            let line = |cookie: &Cookie| {
                let domain = cookie.domain.as_deref().unwrap_or_default();
                let path = cookie.path.as_deref().unwrap_or_default();
                format!("{}={}  {domain}{path}", cookie.name, cookie.value)
            };
            let lines: Vec<String> = cookies.iter().map(line).collect();
            (lines.join("\n"), json!(cookies))
        }
        Action::Set(set) => {
            let cookies = to_set(set, &chosen.url)?;
            put(&mut connection, within, &cookies)?;
            let names: Vec<&str> = cookies.iter().map(|cookie| cookie.name.as_str()).collect();
            let text = format!("set {} cookies: {}", names.len(), names.join(", "));
            (text, json!({"set": names}))
        }
        Action::Clear => {
            call(&mut connection, "clearCookies", within, json!({}))?;
            ("cleared every cookie".to_owned(), json!({"cleared": true}))
        }
    };
    Ok(Output { text, json })
}

/// The browser context a command's cookies live in: its `--context`, else `None` for the
/// default one, which DevTools' `Storage` methods reach only when the id is left out.
pub(crate) fn within<'a>(context: &Context, record: &'a Record) -> Option<&'a str> {
    context.within.as_ref().and(record.context_id.as_deref())
}

/// Every cookie in the browser context `within`, the default one for `None`.
pub(crate) fn all(connection: &mut Connection, within: Option<&str>) -> Result<Vec<Cookie>> {
    let reply = call(connection, "getCookies", within, json!({}))?;
    let cookies = reply.get("cookies").cloned().unwrap_or_default();
    let failed = |error: serde_json::Error| format!("Storage.getCookies: {error}");
    serde_json::from_value(cookies).map_err(|error| Failure::new(Code::Protocol, failed(error)))
}

pub(crate) fn put(connection: &mut Connection, within: Option<&str>, all: &[Cookie]) -> Result<()> {
    call(connection, "setCookies", within, json!({"cookies": all})).map(drop)
}

/// Calls `Storage.<method>` in the browser context `within`.
fn call(
    connection: &mut Connection,
    method: &str,
    within: Option<&str>,
    params: Value,
) -> Result<Value> {
    let mut params = params;
    if let (Some(id), Some(fields)) = (within, params.as_object_mut()) {
        fields.insert("browserContextId".to_owned(), id.into());
    }
    connection.call(&format!("Storage.{method}"), params, None)
}

/// The cookies `set` describes. Cookies from a header or cURL take the attribute flags; a JSON
/// cookie keeps its own and only takes the address when it has neither address nor domain.
fn to_set(set: Set, tab_url: &str) -> Result<Vec<Cookie>> {
    let usage = |message: String| Failure::new(Code::Usage, message);
    let (mut cookies, json, curl_url) = match (&set.curl, set.name, set.value) {
        (Some(file), _, _) => {
            let text = read(file)?;
            let parsed = input::parse(&text);
            let (cookies, url) =
                parsed.map_err(|error| usage(format!("{}: {error}", file.display())))?;
            (cookies, text.trim_start().starts_with(['[', '{']), url)
        }
        (None, Some(name), Some(value)) => (vec![Cookie::new(&name, &value)], false, None),
        _ => return Err(usage("give a name and value, or --curl".to_owned())),
    };
    let url = match (&set.domain, set.url.or(curl_url)) {
        (Some(_), _) => None,
        (None, Some(url)) => Some(url),
        (None, None) if origin_of(tab_url).is_some() => Some(tab_url.to_owned()),
        (None, None) => {
            let message = "the tab shows no web page: give --url or --domain";
            return Err(usage(message.to_owned()));
        }
    };
    for cookie in &mut cookies {
        if cookie.url.is_none() && cookie.domain.is_none() {
            cookie.url.clone_from(&url);
            cookie.domain.clone_from(&set.domain);
            cookie.path.get_or_insert_with(|| set.path.clone());
        }
        if !json {
            cookie.http_only = set.http_only;
            cookie.secure = set.secure;
            cookie.same_site.clone_from(&set.same_site);
            cookie.expires = set.expires;
        }
    }
    Ok(cookies)
}

/// The text of `file`, or of stdin for `-`.
fn read(file: &Path) -> Result<String> {
    let mut text = String::new();
    let read = if file == Path::new("-") {
        io::stdin().read_to_string(&mut text)
    } else {
        std::fs::File::open(file).and_then(|mut opened| opened.read_to_string(&mut text))
    };
    read.map(|_| text).map_err(|error| Failure::io(file, error))
}
