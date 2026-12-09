//! `wait`: for a time, an element, text, an address or a load state, one per call.

use std::thread;
use std::time::{Duration, Instant};

use clap::{ArgGroup, ValueEnum};
use serde_json::{Value, json};

use crate::commands::{Context, Output, current};
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::{Frame, Scope};
use crate::tab;
use crate::target::{self, Target};

const POLL: Duration = Duration::from_millis(150);

/// What to wait for: exactly one of a time, an element, text, an address or a load state.
#[derive(clap::Args)]
#[command(group(ArgGroup::new("condition").required(true).args(["ms", "target", "text", "url", "load"])))]
pub(crate) struct Wait {
    /// Milliseconds to wait.
    ms: Option<u64>,
    /// Until this element, a ref or CSS selector, is visible.
    #[arg(long = "ref", value_name = "TARGET")]
    target: Option<String>,
    /// Until the page shows this text.
    #[arg(long)]
    text: Option<String>,
    /// Until the tab's address matches this pattern: `*` stands for any run of characters
    /// without `/`, `**` for any run at all.
    #[arg(long)]
    url: Option<String>,
    /// Until the tab's page reaches this load state.
    #[arg(long)]
    load: Option<Load>,
    /// Give up after this many milliseconds.
    #[arg(long, default_value_t = 30_000)]
    timeout: u64,
}

/// A page's load states, in the order they come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Load {
    Domcontentloaded,
    #[value(name = "load")]
    Loaded,
    /// No network connections for half a second.
    Networkidle,
}

pub(crate) fn wait(context: &Context, wait: Wait) -> Result<Output> {
    let deadline = Instant::now() + Duration::from_millis(wait.timeout);
    let (what, detail) = if let Some(ms) = wait.ms {
        if let Some(record) = context.store.load(&context.session)? {
            context.budget.begin(&record);
        }
        context.budget.sleep(Duration::from_millis(ms))?;
        (format!("waited {ms}ms"), json!({"ms": ms}))
    } else if let Some(load) = wait.load {
        (
            loaded(context, load, deadline)?,
            json!({"load": format!("{load:?}").to_lowercase()}),
        )
    } else if let Some(pattern) = wait.url {
        let url = at_url(context, &pattern, deadline)?;
        (format!("at {url}"), json!({"url": url}))
    } else {
        let mut scope = Scope::open(context)?;
        let found = match (wait.target, wait.text) {
            (Some(target), _) => visible(&mut scope.frame, &Target::parse(&target)?, deadline)?,
            (None, Some(text)) => shown(&mut scope.frame, &text, deadline)?,
            (None, None) => return Err(Failure::new(Code::Usage, "give one thing to wait for")),
        };
        scope.save(context)?;
        (found, Value::Null)
    };
    Ok(Output {
        json: json!({"waited": what, "detail": detail}),
        text: what,
    })
}

/// Tries `check` until it gives a value or `deadline` passes.
fn until<T>(
    deadline: Instant,
    what: &str,
    mut check: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    loop {
        if let Some(value) = check()? {
            return Ok(value);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Failure::new(Code::Timeout, format!("waited for {what}")));
        }
        thread::sleep(POLL.min(left));
    }
}

fn visible(frame: &mut Frame, target: &Target, deadline: Instant) -> Result<String> {
    until(deadline, &format!("{target} to be visible"), || {
        let element = match target::find(frame, target) {
            Ok(element) => element,
            Err(failure) if matches!(failure.code, Code::NotFound | Code::Protocol) => {
                return Ok(None);
            }
            Err(failure) => return Err(failure),
        };
        let shows = element::state(frame, &element)?.visible();
        Ok(shows.then(|| format!("{} is visible", element.name)))
    })
}

/// Waits until the text of the page, as the accessibility tree reads it, contains `text`.
fn shown(frame: &mut Frame, text: &str, deadline: Instant) -> Result<String> {
    let wanted = squash(text);
    until(deadline, &format!("the text {text:?}"), || {
        let tree = frame.call(
            "Accessibility.getFullAXTree",
            json!({"frameId": frame.place.id}),
        )?;
        let words: String = tree
            .get("nodes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|node| {
                node.pointer("/role/value").and_then(Value::as_str) == Some("StaticText")
            })
            .filter_map(|node| node.pointer("/name/value").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        Ok(squash(&words)
            .contains(&wanted)
            .then(|| format!("the page shows {text:?}")))
    })
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Waits until the tab's address matches `pattern`. The tab is the one the command started
/// on, even if another becomes current meanwhile.
fn at_url(context: &Context, pattern: &str, deadline: Instant) -> Result<String> {
    let (mut record, mut connection, chosen) = current(context)?;
    let url = until(deadline, &format!("an address like {pattern}"), || {
        let tabs = tab::list(&mut connection)?;
        let now = tabs
            .into_iter()
            .find(|tab| tab.id == chosen.id)
            .ok_or_else(|| Failure::new(Code::NoTab, "the tab closed while waiting"))?;
        Ok(glob(pattern, &now.url).then_some(now.url))
    })?;
    record.tab = Some(chosen.id);
    context.store.save(&context.session, &record)?;
    Ok(url)
}

/// Waits for the document in the tab's main frame to reach `load`. Chromium repeats the
/// states the page already reached when a session turns lifecycle events on, so a page that
/// loaded before this command counts too; events of an earlier document do not.
fn loaded(context: &Context, load: Load, deadline: Instant) -> Result<String> {
    let (mut record, mut connection, chosen) = current(context)?;
    let attached = tab::attach(&mut connection, &chosen)?;
    tab::watch_lifecycle(&mut connection, &attached)?;
    let tree = connection.call("Page.getFrameTree", json!({}), Some(&attached.session))?;
    let loader = tab::field(&tree, "/frameTree/frame/loaderId", "Page.getFrameTree")?;
    let name = match load {
        Load::Domcontentloaded => "DOMContentLoaded",
        Load::Loaded => "load",
        Load::Networkidle => "networkIdle",
    };
    let left = deadline.saturating_duration_since(Instant::now());
    connection
        .wait_for(
            |event| {
                event.method == "Page.lifecycleEvent"
                    && event.session.as_deref() == Some(&attached.session)
                    && event.params.get("frameId").and_then(Value::as_str) == Some(&attached.frame)
                    && event.params.get("name").and_then(Value::as_str) == Some(name)
                    && event.params.get("loaderId").and_then(Value::as_str) == Some(&loader)
            },
            left,
            &format!("the page to reach {name}"),
        )
        .map_err(|failure| Failure::new(failure.code, failure.message))?;
    record.tab = Some(chosen.id);
    context.store.save(&context.session, &record)?;
    Ok(format!("the page reached {name}"))
}

/// One piece of an address pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Char(char),
    /// `*`: any run of characters without `/`.
    Star,
    /// `**`: any run of characters.
    Stars,
}

/// Whether `text` matches `pattern`, where `**` stands for any run of characters and `*` for
/// any run without `/`. A pattern without either must match exactly. Takes time in
/// proportion to the pattern's length times the text's, whatever the pattern.
pub(crate) fn glob(pattern: &str, text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let start: Vec<bool> = std::iter::once(true)
        .chain(std::iter::repeat_n(false, text.len()))
        .collect();
    let ends = pieces(pattern).into_iter().fold(start, |matched, piece| {
        let before = std::iter::once(None).chain(text.iter().map(Some));
        match piece {
            Piece::Stars => matched
                .iter()
                .scan(false, |seen, here| {
                    *seen |= *here;
                    Some(*seen)
                })
                .collect(),
            Piece::Star => matched
                .iter()
                .zip(before)
                .scan(false, |last, (here, character)| {
                    *last =
                        *here || (*last && character.is_some_and(|character| *character != '/'));
                    Some(*last)
                })
                .collect(),
            Piece::Char(wanted) => std::iter::once(false)
                .chain(
                    matched
                        .iter()
                        .zip(&text)
                        .map(|(here, character)| *here && *character == wanted),
                )
                .collect(),
        }
    });
    ends.last() == Some(&true)
}

fn pieces(pattern: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for character in pattern.chars() {
        let piece = match (character, pieces.last()) {
            ('*', Some(Piece::Star)) => {
                pieces.pop();
                Piece::Stars
            }
            ('*', _) => Piece::Star,
            (character, _) => Piece::Char(character),
        };
        pieces.push(piece);
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn url_patterns_match_like_playwright_globs() {
        assert!(glob("**/dashboard", "https://example.com/app/dashboard"));
        assert!(glob("https://example.com/*", "https://example.com/login"));
        assert!(!glob("https://example.com/*", "https://example.com/a/b"));
        assert!(glob("**/item/*?x=1", "http://h/item/42?x=1"));
        assert!(glob("http://h/", "http://h/"));
        assert!(!glob("http://h/", "http://h/x"));
        assert!(glob("**", ""));
        let pattern = format!("{}b", "**a".repeat(20));
        assert!(!glob(&pattern, &format!("/{}", "a".repeat(40))));
    }
}
