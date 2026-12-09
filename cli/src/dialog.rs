//! Dialogs. A JavaScript dialog stops its page, every page sharing that page's renderer, and
//! any DevTools call waiting on them, until something answers it. With no daemon, every
//! command runs beside a guard: a second connection attached to every tab and popup that
//! accepts `alert` and `beforeunload`, and answers `confirm` and `prompt` the way
//! `stophium dialog` set, or dismisses them. A dialog that opened while no command ran is
//! dismissed unread by the next command's guard. A long-lived `batch` or `mcp` keeps one guard
//! for all its commands instead: it answers dialogs between commands too, without the plan,
//! and the next command lists them.

mod guard;
#[cfg(test)]
mod tests;

use std::fmt;

use serde_json::{Value, json};

use crate::carried::Answer;
use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::session::Record;
use crate::tab;
pub(crate) use guard::Kept;

/// How a crashed tab is reported, after its id.
const CRASHED: &str =
    "crashed, as when `--limit memory` kills its renderer: `stophium reload` loads it again";

/// What the guard found in a tab: a dialog it answered, or why it could not reach the tab.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answered {
    tab: String,
    found: Found,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    Dialog(Seen),
    /// A dialog that opened while no command ran holds the tab. No session can read it, so the
    /// guard dismissed it unread.
    Held,
    /// The tab's renderer is gone, as when `--limit memory` kills it.
    Crashed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    kind: String,
    message: String,
    accepted: bool,
    /// The answer `stophium dialog` set, when this dialog took it.
    planned: Option<Answer>,
}

/// What the kept guard answered since the last command, once it watches the record's browser
/// and takes the record's plan for this command.
fn begin(kept: &Kept, record: Record) -> Vec<Answered> {
    let (url, plan) = (record.ws_url, record.carried.dialog);
    let first = plan.clone();
    let answered = kept.on(
        &url,
        || guard::start(&url, first),
        |guard| guard.shared().swap(plan),
    );
    answered.unwrap_or_default()
}

/// Runs `command` with a guard answering dialogs in the session's browser, and lists in its
/// output the dialogs the guard answered.
pub(crate) fn guarded(
    context: &Context,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let before = context.record().ok().flatten();
    let (outcome, answered) = if let Some(held) = &context.held {
        let mut answered = before.map_or_default(|before| begin(&held.guard, before));
        let outcome = command();
        let during = held.guard.with(|guard| guard.shared().swap(None));
        answered.extend(during.unwrap_or_default());
        held.detach();
        (outcome, answered)
    } else {
        let guard = before.and_then(|before| guard::start(&before.ws_url, before.carried.dialog));
        let outcome = command();
        (
            outcome,
            guard.map_or_default(|guard| guard.stop().swap(None)),
        )
    };
    let used = answered.iter().find_map(|dialog| match &dialog.found {
        Found::Dialog(seen) => seen.planned.as_ref(),
        Found::Held | Found::Crashed => None,
    });
    if let (Some(used), Ok(Some(mut record))) = (used, context.record())
        && record.carried.dialog.as_ref() == Some(used)
    {
        record.carried.dialog = None;
        context.save(&record)?;
    }
    outcome.map(|output| mention(output, &answered))
}

impl fmt::Display for Answered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tab = tab::short(&self.tab);
        let seen = match &self.found {
            Found::Dialog(seen) => seen,
            Found::Held => {
                return write!(
                    f,
                    "tab {tab} was held, as by a dialog that opened between commands: dismissed it unread"
                );
            }
            Found::Crashed => {
                return write!(f, "tab {tab} {CRASHED}");
            }
        };
        let how = if seen.accepted {
            "accepted"
        } else {
            "dismissed"
        };
        write!(f, "dialog {} {:?} {how}", seen.kind, seen.message)?;
        if !seen.accepted && seen.planned.is_none() {
            f.write_str(": to accept it, run `stophium dialog accept` and repeat the action")?;
        }
        Ok(())
    }
}

impl Answered {
    /// The entry in the output's `dialogs`; `None` for a crashed tab, which `crashed` lists.
    fn json(&self) -> Option<Value> {
        let tab = tab::short(&self.tab);
        match &self.found {
            Found::Dialog(seen) => Some(json!({
                "tab": tab, "type": seen.kind, "message": seen.message, "accepted": seen.accepted,
            })),
            Found::Held => {
                Some(json!({"tab": tab, "type": null, "message": null, "accepted": false}))
            }
            Found::Crashed => None,
        }
    }
}

/// Adds what the guard found while the command ran to its output: the dialogs it answered in
/// `dialogs`, and the tabs that crashed in `crashed`.
fn mention(mut output: Output, answered: &[Answered]) -> Output {
    for dialog in answered {
        output.text.push('\n');
        output.text.push_str(&dialog.to_string());
    }
    let dialogs: Vec<Value> = answered.iter().filter_map(Answered::json).collect();
    let crashed: Vec<&str> = answered
        .iter()
        .filter(|answered| answered.found == Found::Crashed)
        .map(|answered| tab::short(&answered.tab))
        .collect();
    let Some(fields) = output.json.as_object_mut() else {
        return output;
    };
    if !dialogs.is_empty() {
        fields.insert("dialogs".to_owned(), dialogs.into());
    }
    if !crashed.is_empty() {
        fields.insert("crashed".to_owned(), crashed.into());
    }
    output
}

/// Sets how the next `confirm` or `prompt` is answered.
pub(crate) fn plan(context: &Context, answer: Answer) -> Result<Output> {
    let (mut record, _) = crate::commands::running(context)?;
    let text = match (&answer.accept, &answer.text) {
        (true, Some(text)) => format!("the next confirm or prompt will be accepted with {text:?}"),
        (true, None) => "the next confirm or prompt will be accepted".to_owned(),
        (false, _) => "the next confirm or prompt will be dismissed".to_owned(),
    };
    let json = json!({"accept": answer.accept, "text": answer.text});
    record.carried.dialog = Some(answer);
    context.save(&record)?;
    Ok(Output { text, json })
}
