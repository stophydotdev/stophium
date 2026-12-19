//! `stophium challenge`, and how commands that load a page report a bot challenge on it.

use std::time::Duration;

use serde_json::{Value, json};

use crate::browser::limit;
use crate::browser::tab::{self, Attached};
use crate::cdp::Connection;
use crate::cli::commands::{Context, Output, current_attached};
use crate::failure::{Code, Failure, Ran, Result};
use crate::net::challenge::{self, Challenge};

/// How long a command that loads a page waits for a challenge on it to clear by itself.
#[derive(clap::Args, Clone, Copy, Debug)]
pub(crate) struct Wait {
    /// How long to wait for a bot challenge to clear by itself, such as `15s` or `500ms`.
    #[arg(
        long = "challenge-wait",
        value_name = "DURATION",
        default_value = "15s",
        value_parser = duration
    )]
    pub(crate) wait: Duration,
}

impl Default for Wait {
    fn default() -> Self {
        Self {
            wait: Duration::from_secs(15),
        }
    }
}

/// [`challenge::landed`] for a command: a challenge that did not clear fails it.
pub(crate) fn landed(
    connection: &mut Connection,
    tab: &Attached,
    response: Option<Value>,
    wait: Duration,
) -> Result<Option<Challenge>> {
    match challenge::landed(connection, tab, response, wait)? {
        Some((shown, url)) if !shown.cleared => Err(challenged(&shown, &url)),
        landed => Ok(landed.map(|(shown, _)| shown)),
    }
}

/// Adds a challenge that cleared by itself to the output of the command that loaded the page.
pub(crate) fn mention(mut output: Output, landed: Result<Option<Challenge>>) -> Result<Output> {
    let Some(cleared) = landed? else {
        return Ok(output);
    };
    let ms = cleared.waited.as_millis();
    output.text = format!("{}\nchallenge cleared by itself after {ms} ms", output.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("challenge".to_owned(), report(&cleared, true));
    }
    Ok(output)
}

/// `stophium challenge`: the challenge the tab shows now. It reads the document alone, as the
/// headers of a response that came before the command are gone.
pub(crate) fn check(context: &Context) -> Result<Output> {
    let (mut record, mut connection, chosen, attached) = current_attached(context)?;
    tab::enable(&mut connection, &attached)?;
    let (shown, url) = challenge::shown(&mut connection, &attached)?;
    context.keep(&mut record, &chosen.id)?;
    Ok(Output {
        text: shown.as_ref().map_or_else(|| "none".to_owned(), named),
        json: json!({
            "tab": chosen.short_id(),
            "url": url,
            "challenge": shown.map(|shown| report(&shown, false)),
        }),
    })
}

fn challenged(shown: &Challenge, url: &str) -> Failure {
    let (ms, named) = (shown.waited.as_millis(), named(shown));
    let message = format!("challenged by {named} at {url}: not cleared after {ms} ms");
    Failure {
        ran: Ran::Yes,
        extra: Some(json!({"challenge": report(shown, true)})),
        ..Failure::new(Code::Challenged, message)
    }
}

/// The challenge as `vendor (kind)`.
pub(crate) fn named(shown: &Challenge) -> String {
    format!("{} ({})", shown.vendor, shown.kind)
}

/// The challenge's vendor and kind, with whether it cleared and how long the command waited
/// when it `waited`.
fn report(shown: &Challenge, waited: bool) -> Value {
    let mut report = json!({"vendor": shown.vendor, "kind": shown.kind});
    if let Some(fields) = report.as_object_mut().filter(|_| waited) {
        fields.insert("cleared".to_owned(), shown.cleared.into());
        fields.insert("waited_ms".to_owned(), json!(shown.waited.as_millis()));
    }
    report
}

/// Reads a duration in whole milliseconds or seconds, such as `500ms` or `15s`.
pub(crate) fn duration(text: &str) -> std::result::Result<Duration, String> {
    let ms = limit::amount(text, &[("s", 1_000), ("ms", 1)]);
    ms.map(Duration::from_millis)
        .ok_or_else(|| format!("`{text}` is not a duration such as 15s or 500ms"))
}
