//! `stophium block check`: loads an engine compiled from the same lists and rules as the
//! browser's, with each rule's text kept, and says whether it blocks one request and by which
//! rule.

use std::fs;

use adblock::Engine;
use adblock::request::Request;
use serde_json::json;

use crate::block::{self, Flags};
use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::lists::io_failure;

/// The resource types a request can have, named as in filter rules.
const TYPES: [&str; 12] = [
    "document",
    "subdocument",
    "stylesheet",
    "script",
    "image",
    "font",
    "media",
    "object",
    "xhr",
    "websocket",
    "ping",
    "other",
];

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Print whether the engine that the block flags compile to blocks a request, and by which rule.
    Check {
        url: String,
        /// The request's resource type.
        #[arg(long = "type", default_value = "other", value_parser = TYPES)]
        kind: String,
        /// The page that makes the request. Left out, the request counts as third-party.
        #[arg(long)]
        source_url: Option<String>,
        #[command(flatten)]
        flags: Flags,
    },
}

/// What the engine decided for one request.
#[derive(Debug)]
pub(crate) struct Verdict {
    pub(crate) blocked: bool,
    pub(crate) filter: Option<String>,
    exception: Option<String>,
}

pub(crate) fn run(command: Command) -> Result<Output> {
    let Command::Check {
        url,
        kind,
        source_url,
        flags,
    } = command;
    let engine = block::engine_with_rule_text(&flags)?.ok_or_else(|| {
        Failure::new(
            Code::Usage,
            "nothing to check against: pass --block, --rules or --rules-file",
        )
    })?;
    let bytes = fs::read(&engine).map_err(|error| io_failure(&engine, &error))?;
    let verdict = verdict(&bytes, &url, source_url.as_deref().unwrap_or(""), &kind)?;
    let decision = if verdict.blocked {
        "blocked"
    } else {
        "allowed"
    };
    let rule = verdict
        .exception
        .as_ref()
        .filter(|_| !verdict.blocked)
        .or(verdict.filter.as_ref());
    Ok(Output {
        text: rule.map_or_else(|| decision.to_owned(), |rule| format!("{decision}  {rule}")),
        json: json!({
            "url": url,
            "type": kind,
            "blocked": verdict.blocked,
            "filter": verdict.filter,
            "exception": verdict.exception,
            "engine": engine,
        }),
    })
}

/// Loads a serialized engine and checks one request against it.
pub(crate) fn verdict(engine: &[u8], url: &str, source_url: &str, kind: &str) -> Result<Verdict> {
    let mut loaded = Engine::default();
    loaded
        .deserialize(engine)
        .map_err(|error| Failure::new(Code::Lists, format!("engine file: {error:?}")))?;
    let request = Request::new(url, source_url, kind, "GET")
        .map_err(|error| Failure::new(Code::Usage, format!("{url}: {error}")))?;
    let result = loaded.check_network_request(&request);
    let text = |rule: Option<adblock::sourcemap::FilterRuleDebugInfo>| {
        rule.map(|rule| rule.raw_line.clone().unwrap_or_else(|| rule.to_string()))
    };
    Ok(Verdict {
        blocked: result.should_block(),
        filter: text(result.filter),
        exception: text(result.exception),
    })
}
