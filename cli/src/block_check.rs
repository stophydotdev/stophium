//! `stophium block check`: loads an engine compiled from the same lists and rules as the
//! browser's, with each rule's text kept, and says whether it blocks one request and by which
//! rule.

use std::fs;

use adblock::Engine;
use adblock::request::Request;
use serde_json::json;

use crate::block::{Flags, engine_at};
use crate::commands::Output;
use crate::failure::{Code, Failure, Result};

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Print whether the engine that the block flags compile to blocks a request, and by which rule.
    Check {
        url: String,
        /// The request's resource type.
        #[arg(long = "type", default_value = "other", value_parser = [
            "document", "subdocument", "stylesheet", "script", "image", "font", "media", "object",
            "xhr", "websocket", "ping", "other",
        ])]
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
    let nothing = "nothing to check against: pass --block, --rules or --rules-file";
    let engine = engine_at(&crate::home::cache()?, &flags, true)?;
    let engine = engine.ok_or_else(|| Failure::new(Code::Usage, nothing))?;
    let bytes = fs::read(&engine).map_err(|error| Failure::io(&engine, error))?;
    let verdict = verdict(&bytes, &url, source_url.as_deref().unwrap_or(""), &kind)?;
    let decision = if verdict.blocked {
        "blocked"
    } else {
        "allowed"
    };
    let exception = verdict.exception.as_ref().filter(|_| !verdict.blocked);
    Ok(Output {
        text: match exception.or(verdict.filter.as_ref()) {
            Some(rule) => format!("{decision}  {rule}"),
            None => decision.to_owned(),
        },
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
