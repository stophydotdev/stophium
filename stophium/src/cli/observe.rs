//! What the agent sees after a command changes the page: what changed since its last snapshot
//! of the tab, or the whole new page after a navigation, so it needs no snapshot of its own.
//!
//! The CLI keeps no process between commands, so the last snapshot of each tab is kept in a
//! file in the session's folder, which goes with the session.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cdp::frame::Frame;
use crate::cli::commands::{Context, Output};
use crate::cli::session;
use crate::cli::snapshot::diff::{self, Change, Kept, Mode};
use crate::cli::snapshot::{self, Labelled, MAX_CHARS};
use crate::failure::{Failure, Result};
use crate::{browser::page, poll};

#[cfg(test)]
mod tests;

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

const POLL: Duration = Duration::from_millis(100);
/// The page is settled once it holds still this long after an action.
const QUIET: Duration = Duration::from_millis(300);
/// Past this, a page that keeps changing, such as one with a ticking clock, is read as it is.
const LIMIT: Duration = Duration::from_secs(5);
/// How long a page an action started to load may take to load, as long as `open` allows.
const LOAD: Duration = Duration::from_secs(30);

/// Reads the page in `frame`, the tab `tab`'s, and says what changed since the last snapshot
/// kept for that tab: in `mode`, or else the mode of that snapshot, without its `within` once
/// that element is gone from the page. A new document, a tab with no snapshot kept, or a diff past
/// [`FRESH_PERCENT`] prints the whole snapshot. Keeps this one.
pub(crate) fn look(
    context: &Context,
    frame: &mut Frame,
    tab: &str,
    mode: Option<Mode>,
) -> Result<Output> {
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
            return look(context, frame, tab, Some(whole));
        }
        page => page?,
    };
    let fresh = page.render(&mode);
    let now = Kept::of(&page, mode);
    save(&path, &now)?;
    let same_document = last.filter(|last| last.document == now.document);
    let changes = same_document.map(|before| diff::diff(&before, &now));
    match changes {
        Some(changes) if changes.is_empty() => Ok(Output::new(
            "no change since the last snapshot",
            json!({"kind": "unchanged"}),
        )),
        Some(changes) => {
            let text = diff::text(&changes);
            let short = text.chars().count() * 100;
            if short <= FRESH_PERCENT * fresh.text.chars().count() {
                let changes: Vec<Value> = changes.iter().map(change_json).collect();
                let json = json!({"kind": "diff", "diff": text, "changes": changes});
                return Ok(Output::new(text, json));
            }
            Ok(whole_page(fresh))
        }
        None => Ok(whole_page(fresh)),
    }
}

/// Waits for what an action started to settle, then adds what changed on the page to the
/// action's output: in its text after a blank line, and as `page` in its JSON. A page that
/// cannot be read leaves the output as it was, with the reason, as the action itself worked;
/// one the `--limit bytes` cap cut short is not read, as it is not whole and reading it costs
/// more than the cap meant to spend.
pub(crate) fn after(context: &Context, frame: &mut Frame, tab: &str, output: Output) -> Output {
    if !context.observe || context.budget.refused().is_some() {
        return output;
    }
    settle(frame);
    let seen = look(context, frame, tab, None);
    let Output { mut text, mut json } = output;
    let seen = seen.unwrap_or_else(|failure| {
        let message = format!("could not read the page after: {}", failure.message);
        Output::new(message, Value::Null)
    });
    text = format!("{text}\n\n{}", seen.text);
    if let Some(fields) = json.as_object_mut() {
        fields.insert("page".to_owned(), seen.json);
    }
    Output { text, json }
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

/// Forgets the frame's earlier loads, so [`settle`] waits only for one the action starts.
pub(crate) fn before(frame: &mut Frame) {
    let place = (frame.place.session.as_str(), frame.place.id.as_str());
    page::forget_loads(&mut frame.connection, place);
}

/// Waits until the page holds still for [`QUIET`]: a document an action started to load has
/// loaded and what the page says has stopped changing. Gives up quietly after [`LIMIT`].
pub(crate) fn settle(frame: &mut Frame) {
    let mut last = signature(frame).ok();
    let mut moved = Instant::now();
    poll::until(LIMIT, POLL, || {
        let place = (frame.place.session.as_str(), frame.place.id.as_str());
        match page::follow(&mut frame.connection, place, Duration::ZERO, LOAD) {
            Ok(false) => {}
            Ok(true) => moved = Instant::now(),
            Err(_) => return Some(()),
        }
        let now = signature(frame).ok();
        if now != last {
            (last, moved) = (now, Instant::now());
        }
        (moved.elapsed() >= QUIET).then_some(())
    });
}

/// The page's document and a hash of what it says, without the focus an action moves.
pub(crate) fn signature(frame: &mut Frame) -> Result<(String, u64)> {
    let mut hasher = DefaultHasher::new();
    for node in snapshot::full_tree(frame)?.nodes {
        node.role().hash(&mut hasher);
        node.raw_text().hash(&mut hasher);
    }
    Ok((frame.loader()?, hasher.finish()))
}

fn kept_path(context: &Context, tab: &str) -> Result<PathBuf> {
    let folder = context.store.folder(&context.session)?;
    Ok(folder
        .join("snapshots")
        .join(session::file_name(tab, "tab")?))
}

/// The snapshot kept at `path`; `None` when there is none or it cannot be read, as then the
/// whole page prints.
fn load(path: &Path) -> Option<Kept> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Writes through a temporary file, so a command running beside never reads half of it.
fn save(path: &Path, kept: &Kept) -> Result<()> {
    let text = serde_json::to_vec(kept).map_err(|error| Failure::io(path, error))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| Failure::io(dir, error))?;
    }
    let partial = path.with_extension(format!("json.{}.partial", std::process::id()));
    fs::write(&partial, text).map_err(|error| Failure::io(&partial, error))?;
    fs::rename(&partial, path).map_err(|error| Failure::io(path, error))
}
