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
use crate::cli::snapshot::{self, Labelled, MAX_CHARS, Region};
use crate::failure::Result;
use kept::{kept_path, load, save};
pub(crate) use settle::signature;
use settle::{Sample, settle};

/// The mode of a tab the agent has not snapshot yet: the elements it can act on, as an agent
/// first asks for; `read` gives what the page says. The changes after it keep their text.
fn first_mode() -> Mode {
    Mode::whole(true, MAX_CHARS)
}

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
    Ok(compare(context, frame, (tab, mode), None)?.0)
}

/// [`look`] on the tab and in the mode given, with the changes it found: every line of the
/// page, marked `=`, when it printed the whole page. `first` is a read of the page to use again.
fn compare(
    context: &Context,
    frame: &mut Frame,
    (tab, mode): (&str, Option<Mode>),
    first: Option<Sample>,
) -> Result<(Output, Vec<Change>)> {
    let path = kept_path(context, tab)?;
    let last = load(&path);
    let given = mode.is_some();
    let mode = mode.or_else(|| last.as_ref().map(|last| last.mode.clone()));
    let mode = mode.unwrap_or_else(first_mode);
    let first = first.map(|first| (first.signature.0, first.tree));
    let page = match snapshot::page(frame, &mode, first) {
        Err(_) if !given && mode.within.is_some() => {
            let whole = Mode {
                within: None,
                ..mode
            };
            return compare(context, frame, (tab, Some(whole)), None);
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
            let whole = Mode {
                scope: mode_without_refs_only(&now.mode),
                ..now.mode.clone()
            };
            let short = text.chars().count() * 100;
            if short <= FRESH_PERCENT * page.render(&whole).text.chars().count() {
                let listed: Vec<Value> = changes.iter().map(change_json).collect();
                let json = json!({"kind": "diff", "diff": text, "changes": listed});
                return Ok((Output::new(text, json), changes));
            }
            Ok((whole_page(fresh), now.all()))
        }
        None => Ok((whole_page(fresh), now.all())),
    }
}

/// The tab an action runs in, the page's address before it, whether to wait for what it
/// started to settle, and whether it only sets a field.
pub(crate) struct Before {
    tab: String,
    address: Option<String>,
    settle: bool,
    signature: Option<(String, u64)>,
    field: bool,
}

impl Before {
    /// A tab whose page a command has loaded and waited for itself, so it neither says it
    /// navigated nor waits again.
    pub(crate) fn loaded(tab: &str) -> Self {
        let tab = tab.to_owned();
        Self {
            tab,
            address: None,
            settle: false,
            signature: None,
            field: false,
        }
    }
}

fn forget_loads(frame: &mut Frame) {
    let place = (frame.place.session.as_str(), frame.place.id.as_str());
    page::forget_loads(&mut frame.connection, place);
}

/// The tab, the page's address and its signature before an action that only sets a field
/// when `field`, after forgetting the frame's earlier loads, so [`settle`] waits only for one
/// the action starts. An action between others in a batch reads nothing before it; one that
/// is not a field action still waits for the page to hold still after, so the next command
/// finds what it shows.
pub(crate) fn before(context: &Context, frame: &mut Frame, tab: &str, field: bool) -> Before {
    forget_loads(frame);
    let tab = tab.to_owned();
    let observe = context.observe;
    let address = observe.then(|| address(frame)).flatten();
    let signature = observe.then(|| signature(frame).ok()).flatten();
    Before {
        tab,
        address,
        settle: observe,
        signature,
        field,
    }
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
    if !context.observe && !before.field {
        settle(frame, None, false);
    }
    if !context.observe || context.budget.refused().is_some() {
        return output;
    }
    let first = before
        .settle
        .then(|| settle(frame, before.signature.as_ref(), before.field))
        .flatten();
    let moved = |url: &String| before.address.as_ref().is_some_and(|was| was != url);
    let navigated = address(frame).filter(moved);
    let compared = compare(context, frame, (&before.tab, None), first);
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

/// The scope without `interactive`, so a page is measured with its text, as its diffs are.
fn mode_without_refs_only(mode: &Mode) -> Vec<Region> {
    let scope = mode.scope.iter().copied();
    scope
        .filter(|region| *region != Region::Interactive)
        .collect()
}

/// Reads the page in `frame` as `snapshot` prints it in `mode`, and keeps it as the last
/// snapshot of the tab `tab`.
pub(crate) fn fresh(
    context: &Context,
    frame: &mut Frame,
    tab: &str,
    mode: Mode,
) -> Result<snapshot::Rendered> {
    let page = snapshot::page(frame, &mode, None)?;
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
