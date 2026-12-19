//! `network route` and `network unroute`: rules that answer or fail the page's requests without
//! the network. The session's record keeps them, and the watch in [`crate::cli::overrides`] pauses
//! the requests they match with `Fetch` while commands run; between commands requests are not
//! intercepted.

use std::fs;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use clap::{Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cdp::text;
use crate::cli::commands::{Context, Output};
use crate::cli::contexts;
use crate::cli::overrides::header;
use crate::cli::wait::glob;
use crate::failure::{Failure, Result};

#[derive(Subcommand)]
pub(crate) enum RouteCommand {
    /// Answer or fail the requests whose address matches a pattern, where `*` stands for any
    /// run of characters, while commands run; between commands requests reach the network.
    /// Needs a session started with `--allow route`. The newest matching route decides.
    Route {
        glob: String,
        /// Fail the requests, as a blocked request fails.
        #[arg(long, conflicts_with_all = ["status", "body", "header"])]
        abort: bool,
        /// Answer with this status. Default 200.
        #[arg(long, required_unless_present_any = ["abort", "body"])]
        status: Option<u16>,
        /// Answer with this body: text, or `@path` for a file's content.
        #[arg(long)]
        body: Option<String>,
        /// Answer with this header, `name:value`; repeat it for more.
        #[arg(long)]
        header: Vec<String>,
        /// Only requests of these types, comma separated.
        #[arg(long, value_delimiter = ',')]
        resource_type: Vec<Kind>,
    },
    /// Stop answering requests that match the pattern, or every request without one.
    Unroute { glob: Option<String> },
}

/// What a request loads, as `Fetch` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
pub(crate) enum Kind {
    Document,
    Stylesheet,
    Image,
    Media,
    Font,
    Script,
    Xhr,
    Fetch,
    Eventsource,
    Websocket,
    Manifest,
    Ping,
    Other,
}

/// A rule: requests whose address matches `glob`, and of one of `types` when it names any,
/// get `reply` without reaching the network, or fail without one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Route {
    pub(crate) glob: String,
    #[serde(default)]
    pub(crate) types: Vec<Kind>,
    pub(crate) reply: Option<Reply>,
}

/// An answer, as `Fetch.fulfillRequest` takes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reply {
    response_code: u16,
    response_headers: Vec<Value>,
    /// The body, in base64.
    body: String,
}

impl Route {
    /// The `Fetch.enable` pattern that pauses the requests the route may match. `Fetch` reads
    /// `?` as any one character and `\` as an escape.
    pub(crate) fn pattern(&self) -> Value {
        let literal = self.glob.replace('\\', "\\\\").replace('?', "\\?");
        json!({"urlPattern": literal})
    }

    fn matches(&self, url: &str, kind: &str) -> bool {
        let typed = |each: &Kind| format!("{each:?}").eq_ignore_ascii_case(kind);
        glob(&self.glob, url, true) && (self.types.is_empty() || self.types.iter().any(typed))
    }
}

/// The call that answers the paused request in `params`: the newest route that matches it
/// fulfills or fails it, and one that no route matches goes on to the network.
pub(crate) fn answer(routes: &[Route], params: &Value) -> (&'static str, Value) {
    let id = params.get("requestId").cloned().unwrap_or_default();
    let url = text(params, "/request/url").unwrap_or_default();
    let kind = text(params, "/resourceType").unwrap_or_default();
    let route = routes.iter().rev().find(|route| route.matches(url, kind));
    match route.map(|route| &route.reply) {
        None => ("Fetch.continueRequest", json!({"requestId": id})),
        Some(None) => (
            "Fetch.failRequest",
            json!({"requestId": id, "errorReason": "Failed"}),
        ),
        Some(Some(reply)) => {
            let mut fulfill = serde_json::to_value(reply).unwrap_or_default();
            if let Some(fields) = fulfill.as_object_mut() {
                fields.insert("requestId".to_owned(), id);
            }
            ("Fetch.fulfillRequest", fulfill)
        }
    }
}

pub(crate) fn run(context: &Context, command: RouteCommand) -> Result<Output> {
    let (mut record, _) = contexts::session(context)?;
    let routes = &mut record.carried.overrides.routes;
    let output = match command {
        RouteCommand::Route {
            glob,
            abort,
            status,
            body,
            header,
            resource_type,
        } => {
            let reply = (!abort)
                .then(|| reply(status, body.as_deref(), &header))
                .transpose()?;
            let code = reply.as_ref().map(|reply| reply.response_code);
            let how = code.map_or_else(
                || "failing".to_owned(),
                |code| format!("answering {code} to"),
            );
            let output = Output {
                text: format!("{how} requests to {glob} while commands run"),
                json: json!({"route": glob, "abort": abort, "status": code}),
            };
            routes.retain(|route| route.glob != glob);
            routes.push(Route {
                glob,
                types: resource_type,
                reply,
            });
            output
        }
        RouteCommand::Unroute { glob } => {
            let before = routes.len();
            routes.retain(|route| glob.as_ref().is_some_and(|glob| *glob != route.glob));
            let removed = before - routes.len();
            Output {
                text: format!(
                    "removed {removed} route{}",
                    if removed == 1 { "" } else { "s" }
                ),
                json: json!({"removed": removed}),
            }
        }
    };
    context.store.save(&context.session, &record)?;
    Ok(output)
}

/// The answer a route gives: `status`, the `headers`, and `body`, read from a file when it
/// starts with `@`. A JSON body without a type is sent as `application/json`.
fn reply(status: Option<u16>, body: Option<&str>, headers: &[String]) -> Result<Reply> {
    let body = match body.map(|body| body.strip_prefix('@').ok_or(body)) {
        Some(Ok(path)) => fs::read(path).map_err(|error| Failure::io(Path::new(path), error))?,
        Some(Err(text)) => text.as_bytes().to_vec(),
        None => Vec::new(),
    };
    let mut pairs = headers
        .iter()
        .map(|pair| header(pair))
        .collect::<Result<Vec<_>>>()?;
    let typed = pairs
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    if !typed && serde_json::from_slice::<Value>(&body).is_ok() {
        pairs.push(("Content-Type".to_owned(), "application/json".to_owned()));
    }
    Ok(Reply {
        response_code: status.unwrap_or(200),
        response_headers: pairs
            .into_iter()
            .map(|(name, value)| json!({"name": name, "value": value}))
            .collect(),
        body: STANDARD.encode(body),
    })
}

/// The file a route's `--body @path` reads, which reaches past the page like any other path.
pub(crate) fn body_file(command: &RouteCommand) -> Option<&Path> {
    let RouteCommand::Route {
        body: Some(body), ..
    } = command
    else {
        return None;
    };
    body.strip_prefix('@').map(Path::new)
}
