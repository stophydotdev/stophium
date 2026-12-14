//! `wait`: for a time, an element, text, an address or a load state, one per call.

use std::time::{Duration, Instant};

use clap::{ArgGroup, ValueEnum};
use serde_json::{Value, json};

use crate::commands::{self, Context, Output, current, current_attached};
use crate::failure::{Code, Failure, Result};
use crate::frame::{Frame, Scope};
use crate::page;
use crate::poll;
use crate::snapshot;
use crate::tab;
use crate::target::{self, Target};
use crate::{element, eval};

mod glob;

pub(crate) use glob::glob;

const POLL: Duration = Duration::from_millis(150);

/// What to wait for: exactly one of a time, an element, text, an address, a load state or a
/// script.
#[derive(clap::Args)]
#[command(group(ArgGroup::new("condition").required(true).args(["ms", "target", "text", "url", "load", "function"])))]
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
    /// Until this JavaScript expression is truthy, checked in the page's main world, where
    /// the page can see it. Needs a session started with `--allow eval`.
    #[arg(long = "fn", value_name = "JS")]
    function: Option<String>,
    /// Give up after this many milliseconds.
    #[arg(long, default_value_t = 30_000)]
    timeout: u64,
}

impl Wait {
    /// Whether it runs a script in the page.
    pub(crate) fn script(&self) -> bool {
        self.function.is_some()
    }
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

impl Load {
    /// The `Page.lifecycleEvent` name Chromium gives this state.
    pub(crate) fn event(self) -> &'static str {
        match self {
            Self::Domcontentloaded => "DOMContentLoaded",
            Self::Loaded => "load",
            Self::Networkidle => "networkIdle",
        }
    }
}

/// Prints `ok`, or for an address or a script, the address reached or the value returned.
pub(crate) fn wait(context: &Context, wait: Wait) -> Result<Output> {
    let deadline = Instant::now() + Duration::from_millis(wait.timeout);
    let found = wait.url.is_some() || wait.script();
    let (what, detail) = if let Some(ms) = wait.ms {
        pause(context, Duration::from_millis(ms))?;
        (format!("waited {ms}ms"), json!({"ms": ms}))
    } else if let Some(load) = wait.load {
        let detail = json!({"load": format!("{load:?}").to_lowercase()});
        (loaded(context, load, deadline)?, detail)
    } else if let Some(pattern) = wait.url {
        let url = at_url(context, &pattern, deadline)?;
        (format!("at {url}"), json!({"url": url}))
    } else {
        (on_page(context, wait, deadline)?, Value::Null)
    };
    let text = if found { what.as_str() } else { "ok" };
    Ok(Output::new(text, json!({"waited": what, "detail": detail})))
}

/// Waits for `time`, the guard's start included. While the session's browser runs, the plan
/// answers the dialogs of the tab other commands would pick, and a plain command reads its
/// guard's connection so the guard answers them as they open. A wait that names a `--context`
/// or `--tab` needs the browser, as every command that acts in one does; a bare one is a plain
/// timer without it.
fn pause(context: &Context, time: Duration) -> Result<()> {
    let begun = Instant::now();
    let browser = if context.within.is_some() || context.tab.is_some() {
        commands::running(context).map(Some)?
    } else {
        context.browser()?
    };
    let Some((record, mut connection)) = browser else {
        return context.budget.sleep(time);
    };
    commands::pick(context, &record, &mut connection)?;
    let left = time.saturating_sub(begun.elapsed());
    if context.held.is_some() {
        return context.budget.sleep(left);
    }
    connection.read_until(left, "wait", || false)
}

/// Waits until the element `--ref` names is visible, `--fn` is truthy, or else until the page
/// shows `--text`.
fn on_page(context: &Context, wait: Wait, deadline: Instant) -> Result<String> {
    let mut scope = Scope::open(context)?;
    let frame = &mut scope.frame;
    let found = if let Some(target) = wait.target {
        let target = Target::parse(&target)?;
        let what = format!("{target} to be visible");
        until(deadline, &what, || visible(frame, &target))?
    } else if let Some(script) = wait.function {
        until(deadline, &format!("`{script}` to be truthy"), || {
            let result = eval::evaluate(frame, &script)?;
            let value = eval::value(&result);
            let value = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            Ok(truthy(&result).then(|| format!("`{script}` returned {value}")))
        })?
    } else {
        let text = wait.text.unwrap_or_default();
        let wanted = squash(&text);
        until(deadline, &format!("the text {text:?}"), || {
            let shows = squash(&snapshot::words(frame)?).contains(&wanted);
            Ok(shows.then(|| format!("the page shows {text:?}")))
        })?
    };
    scope.save(context)?;
    Ok(found)
}

/// What to print once `target` is visible; `None` while it is hidden or not on the page yet.
fn visible(frame: &mut Frame, target: &Target) -> Result<Option<String>> {
    let (element, state) = if let Target::Css(selector) = target {
        match element::state_of_first(frame, selector) {
            Ok(Some(found)) => found,
            Ok(None) => return Ok(None),
            Err(failure) if failure.code == Code::Protocol => return Ok(None),
            Err(failure) => return Err(failure),
        }
    } else {
        let element = match target::find(frame, target) {
            Err(failure) if matches!(failure.code, Code::NotFound | Code::Protocol) => {
                return Ok(None);
            }
            found => found?,
        };
        let state = element::state(frame, &element)?;
        (element, state)
    };
    let shows = state.visible();
    Ok(shows.then(|| format!("{} is visible", element.name)))
}

/// Tries `check` until it gives a value or `deadline` passes. Waiting acts on nothing, so a
/// wait that runs out says no action ran.
fn until<T>(
    deadline: Instant,
    what: &str,
    mut check: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    let limit = deadline.saturating_duration_since(Instant::now());
    poll::until(limit, POLL, || check().transpose())
        .unwrap_or_else(|| Err(Failure::new(Code::Timeout, format!("waited for {what}"))))
}

/// Whether a `Runtime.RemoteObject` holds a value JavaScript takes as true.
fn truthy(result: &Value) -> bool {
    let falsy = [json!(false), json!(0), json!(""), Value::Null];
    if let Some(value) = result.get("value") {
        return !falsy.contains(value);
    }
    let unserializable = result.get("unserializableValue").and_then(Value::as_str);
    !matches!(unserializable, None | Some("NaN" | "-0" | "0n"))
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Waits until the tab's address matches `pattern`. The tab is the one the command started
/// on, even if another becomes current meanwhile.
fn at_url(context: &Context, pattern: &str, deadline: Instant) -> Result<String> {
    let (mut record, mut connection, chosen) = current(context)?;
    let url = until(deadline, &format!("an address like {pattern}"), || {
        let tabs = tab::list(&mut connection, None)?;
        let now = tabs.into_iter().find(|tab| tab.id == chosen.id);
        let now = now.ok_or_else(|| Failure::new(Code::NoTab, "the tab closed while waiting"))?;
        Ok(glob(pattern, &now.url, false).then_some(now.url))
    })?;
    context.keep(&mut record, &chosen.id)?;
    Ok(url)
}

/// Waits for the document in the tab's main frame to reach `load`. Chromium repeats the
/// states the page already reached when a session turns lifecycle events on, so a page that
/// loaded before this command counts too; events of an earlier document do not.
fn loaded(context: &Context, load: Load, deadline: Instant) -> Result<String> {
    let (mut record, mut connection, chosen, attached) = current_attached(context)?;
    tab::enable(&mut connection, &attached)?;
    tab::watch_lifecycle(&mut connection, &attached)?;
    let tree = connection.call("Page.getFrameTree", json!({}), Some(&attached.session))?;
    let loader = crate::cdp::field(&tree, "/frameTree/frame/loaderId", "Page.getFrameTree")?;
    let name = load.event();
    let left = deadline.saturating_duration_since(Instant::now());
    let what = format!("the page to reach {name}");
    connection
        .wait_for(page::lifecycle(&attached, name, &loader), left, &what)
        .map_err(|failure| Failure::new(failure.code, failure.message))?;
    context.keep(&mut record, &chosen.id)?;
    Ok(format!("the page reached {name}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::truthy;
    use crate::failure::Code;
    use crate::testing::{Session, run};

    /// With no browser running, a timed wait in a context or tab the command names fails as
    /// `get title` does there, and a bare one is a plain timer.
    #[test]
    fn a_timed_wait_in_a_named_context_or_tab_needs_the_browser() {
        let session = Session::new();
        for named in [["--context", "missing"], ["--tab", "x"]] {
            let words = [&named[..], &["wait", "1"]].concat();
            let failed = run(&session.context, &words).unwrap_err();
            assert_eq!(failed.code, Code::NoSession, "{named:?}: {failed}");
        }
        run(&session.context, &["wait", "1"]).unwrap();
    }

    #[test]
    fn script_values_are_truthy_as_in_javascript() {
        let falsy = [
            json!({"value": 0}),
            json!({"value": ""}),
            json!({"value": null}),
            json!({"type": "undefined"}),
            json!({"unserializableValue": "NaN"}),
            json!({"unserializableValue": "-0"}),
            json!({"value": false}),
        ];
        assert!(!falsy.iter().any(truthy));
        let truthy_ones = [
            json!({"value": "0"}),
            json!({"value": []}),
            json!({"value": 1}),
            json!({"unserializableValue": "Infinity"}),
            json!({"unserializableValue": "1n"}),
        ];
        assert!(truthy_ones.iter().all(truthy));
    }
}
