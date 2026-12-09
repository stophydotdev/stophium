//! The `cookies` command: print, set and clear the session's cookies through DevTools.

use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::commands::{Context, Output, current};
use crate::cookie_input;
use crate::failure::{Code, Failure, Result};
use crate::storage::origin_of;

/// A cookie as DevTools reports and accepts it, and as state files keep it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
        Self {
            name: name.to_owned(),
            value: value.to_owned(),
            url: None,
            domain: None,
            path: None,
            expires: None,
            http_only: false,
            secure: false,
            same_site: None,
            partition_key: None,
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

pub(crate) fn run(context: &Context, action: Option<Action>) -> Result<Output> {
    let (_, mut connection, chosen) = current(context)?;
    match action.unwrap_or(Action::Get) {
        Action::Get => {
            let cookies = all(&mut connection)?;
            let text = cookies
                .iter()
                .map(|cookie| {
                    let domain = cookie.domain.as_deref().unwrap_or_default();
                    let path = cookie.path.as_deref().unwrap_or_default();
                    format!("{}={}  {domain}{path}", cookie.name, cookie.value)
                })
                .collect::<Vec<_>>()
                .join("\n");
            Ok(Output {
                text,
                json: json!(cookies),
            })
        }
        Action::Set(set) => {
            let cookies = to_set(&set, &chosen.url)?;
            put(&mut connection, &cookies)?;
            let names: Vec<&str> = cookies.iter().map(|cookie| cookie.name.as_str()).collect();
            Ok(Output {
                text: format!("set {} cookies: {}", names.len(), names.join(", ")),
                json: json!({"set": names}),
            })
        }
        Action::Clear => {
            connection.call("Storage.clearCookies", json!({}), None)?;
            Ok(Output {
                text: "cleared every cookie".to_owned(),
                json: json!({"cleared": true}),
            })
        }
    }
}

/// Every cookie in the browser's default context.
pub(crate) fn all(connection: &mut Connection) -> Result<Vec<Cookie>> {
    let reply = connection.call("Storage.getCookies", json!({}), None)?;
    serde_json::from_value(reply.get("cookies").cloned().unwrap_or_default())
        .map_err(|error| Failure::new(Code::Protocol, format!("Storage.getCookies: {error}")))
}

pub(crate) fn put(connection: &mut Connection, cookies: &[Cookie]) -> Result<()> {
    connection.call("Storage.setCookies", json!({"cookies": cookies}), None)?;
    Ok(())
}

/// The cookies `set` describes. Cookies from a header or cURL take the attribute flags; a
/// JSON cookie keeps its own and only takes the address when it has neither address nor domain.
fn to_set(set: &Set, tab_url: &str) -> Result<Vec<Cookie>> {
    let (mut cookies, from_json, curl_url) = if let Some(file) = &set.curl {
        let text = read_input(file)?;
        let parsed = cookie_input::parse(&text)
            .map_err(|error| Failure::new(Code::Usage, format!("{}: {error}", file.display())))?;
        let from_json = text.trim_start().starts_with(['[', '{']);
        (parsed.cookies, from_json, parsed.url)
    } else {
        let (Some(name), Some(value)) = (&set.name, &set.value) else {
            return Err(Failure::new(
                Code::Usage,
                "give a name and value, or --curl",
            ));
        };
        (vec![Cookie::new(name, value)], false, None)
    };
    let url =
        match (&set.domain, set.url.clone().or(curl_url)) {
            (Some(_), _) => None,
            (None, Some(url)) => Some(url),
            (None, None) => Some(origin_of(tab_url).map(|_| tab_url.to_owned()).ok_or_else(
                || {
                    Failure::new(
                        Code::Usage,
                        "the tab shows no web page: give --url or --domain",
                    )
                },
            )?),
        };
    for cookie in &mut cookies {
        if cookie.url.is_none() && cookie.domain.is_none() {
            cookie.url.clone_from(&url);
            cookie.domain.clone_from(&set.domain);
            cookie.path.get_or_insert_with(|| set.path.clone());
        }
        if !from_json {
            cookie.http_only = set.http_only;
            cookie.secure = set.secure;
            cookie.same_site.clone_from(&set.same_site);
            cookie.expires = set.expires;
        }
    }
    Ok(cookies)
}

fn read_input(file: &Path) -> Result<String> {
    let failed = |error: io::Error| Failure::new(Code::Io, format!("{}: {error}", file.display()));
    if file == Path::new("-") {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text).map_err(failed)?;
        return Ok(text);
    }
    fs::read_to_string(file).map_err(failed)
}
