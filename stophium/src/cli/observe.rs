//! What the agent sees after a command changes the page: what the action did, and what changed
//! since its last snapshot of the tab or the whole new page after a navigation, so it needs no
//! snapshot of its own.

mod kept;
mod outcome;
mod settle;
#[cfg(test)]
mod tests;

use serde_json::{Value, json};

use crate::browser::page;
use crate::cdp::frame::Frame;
use crate::cli::commands::{Context, Output};
use crate::cli::snapshot::diff::{self, Change, Kept, Mode};
use crate::cli::snapshot::{self, Labelled, MAX_CHARS};
use crate::failure::Result;
use kept::{kept_path, load, save};
pub(crate) use settle::{settle, signature};

/// The mode of a tab the agent has not snapshot yet: the whole page, as `snapshot` prints it.
const FIRST_MODE: Mode = Mode {
    max_chars: MAX_CHARS,
    scope: Vec::new(),
    within: None,
};

/// A diff longer than this percentage of the page's own snapshot prints the snapshot instead.
/// `chromium/checks/diff_share.py` measured diffs after changes in place at 7 to 57% of the
/// snapshot, and after pages that replace their content without a navigation at 122% and more.
const FRESH_PERCENT: usize = 75;

/// Reads the page in `frame`, the tab `tab`'s, and says what changed since the last snapshot
/// kept for that tab: in `mode`, or else the mode of that snapshot, without its `within` once
/// that element is gone from the page. A new document, a tab with no snapshot kept, or a diff
/// past [`FRESH_PERCENT`] prints the whole snapshot. Keeps this one.
pub(crate) fn look(
    context: &Context,
    frame: &mut Frame,
    tab: &str,
    mode: Option<Mode>,
) -> Result<Output> {
    Ok(compare(context, frame, tab, mode)?.0)
}

/// [`look`], with the changes it found: every line of the page, marked `=`, when it printed
/// the whole page.
fn compare(
    context: &Context,
    frame: &mut Frame,
    tab: &str,
    mode: Option<Mode>,
) -> Result<(Output, Vec<Change>)> {
    let path = kept_path(context, tab)?;
    let last = load(&path);
    let given = mode.is_some();
    let mode = mode.or_else(|| last.as_ref().map(|last| last.mode.clone()));
    let mode = mode.unwrap_or(FIRST_MODE);
    let page = match snapshot::page(frame, &mode) {
        Err(_) if !given && mode.within.is_some() => {
            let whole = Mode {
                within: None,
                ..mode
            };
            return compare(context, frame, tab, Some(whole));
        }
        page => page?,
    };
    let fresh = page.render(&mode);
    let now = Kept::of(&page, mode);
    save(&path, &now)?;
    let same_document = last.filter(|last| last.document == now.document);
    let changes = same_document.map(|before| diff::diff(&before, &now));
    match changes {
        Some(changes) if changes.is_empty() => Ok((
            Output::new(
                "no change since the last snapshot",
                json!({"kind": "unchanged"}),
            ),
            changes,
        )),
        Some(changes) => {
            let text = diff::text(&changes);
            let short = text.chars().count() * 100;
            if short <= FRESH_PERCENT * fresh.text.chars().count() {
                let listed: Vec<Value> = changes.iter().map(change_json).collect();
                let json = json!({"kind": "diff", "diff": text, "changes": listed});
                return Ok((Output::new(text, json), changes));
            }
            Ok((whole_page(fresh), now.all()))
        }
        None => Ok((whole_page(fresh), now.all())),
    }
}

/// The tab an action runs in, and the page's address before it.
pub(crate) struct Before {
    tab: String,
    address: Option<String>,
}

impl Before {
    /// A tab whose page a command loads itself, so it does not say it navigated.
    pub(crate) fn loading(tab: &str) -> Self {
        let tab = tab.to_owned();
        Self { tab, address: None }
    }
}

/// The tab and the page's address before an action, after forgetting the frame's earlier
/// loads, so [`settle`] waits only for one the action starts.
pub(crate) fn before(frame: &mut Frame, tab: &str) -> Before {
    let place = (frame.place.session.as_str(), frame.place.id.as_str());
    page::forget_loads(&mut frame.connection, place);
    let tab = tab.to_owned();
    let address = address(frame);
    Before { tab, address }
}

/// Waits for what an action started to settle, then adds to the action's output what it did,
/// a line each, and what changed on the page after a blank line; in its JSON as `outcome` and
/// `page`. A page that cannot be read leaves the output as it was, with the reason, as the
/// action itself worked; one the `--limit bytes` cap cut short is not read, as it is not whole
/// and reading it costs more than the cap meant to spend.
pub(crate) fn after(
    context: &Context,
    frame: &mut Frame,
    before: &Before,
    output: Output,
) -> Output {
    if !context.observe || context.budget.refused().is_some() {
        return output;
    }
    settle(frame);
    let moved = |url: &String| before.address.as_ref().is_some_and(|was| was != url);
    let navigated = address(frame).filter(moved);
    let compared = compare(context, frame, &before.tab, None);
    let (seen, changes) = compared.unwrap_or_else(|failure| {
        let message = format!("could not read the page after: {}", failure.message);
        (Output::new(message, Value::Null), Vec::new())
    });
    let said = outcome::said(navigated.as_deref(), &changes);
    let Output { mut text, mut json } = output;
    for line in &said {
        text = format!("{text}\n{line}");
    }
    text = format!("{text}\n\n{}", seen.text);
    if let Some(fields) = json.as_object_mut() {
        fields.insert("outcome".to_owned(), said.into());
        fields.insert("page".to_owned(), seen.json);
    }
    Output { text, json }
}

/// The frame's address with its fragment, which Chromium gives apart.
fn address(frame: &mut Frame) -> Option<String> {
    let info = frame.info().ok()?;
    let url = info.get("url").and_then(Value::as_str)?;
    let fragment = info.get("urlFragment").and_then(Value::as_str);
    Some(format!("{url}{}", fragment.unwrap_or_default()))
}

/// Reads the page in `frame` as `snapshot` prints it in `mode`, and keeps it as the last
/// snapshot of the tab `tab`.
pub(crate) fn fresh(
    context: &Context,
    frame: &mut Frame,
    tab: &str,
    mode: Mode,
) -> Result<snapshot::Rendered> {
    let page = snapshot::page(frame, &mode)?;
    let rendered = page.render(&mode);
    save(&kept_path(context, tab)?, &Kept::of(&page, mode))?;
    Ok(rendered)
}

fn whole_page(fresh: snapshot::Rendered) -> Output {
    let refs: Vec<Value> = fresh.refs.iter().map(Labelled::json).collect();
    let json = json!({"kind": "snapshot", "snapshot": fresh.text, "refs": refs});
    Output::new(fresh.text, json)
}

fn change_json(change: &Change) -> Value {
    json!({
        "change": change.mark.to_string(),
        "ref": change.reference,
        "line": change.text,
        "in": change.parent,
    })
}
