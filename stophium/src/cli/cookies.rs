//! The `cookies` command: print, set and clear the cookies of the command's browser context
//! through DevTools.

mod input;

use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::cli::commands::{Context, Output, current};
use crate::cli::session::Record;
use crate::failure::{Code, Failure, Result};
use crate::state::cookies::{Cookie, all, call, put};
use crate::state::storage::origin_of;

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
