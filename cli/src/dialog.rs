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

use serde_json::{Value, json};

use crate::carried::Answer;
use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::session::Record;
use crate::tab::short;
pub(crate) use guard::Kept;

/// What the guard found in a tab, by the tab's id.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// A dialog it answered, with the answer `stophium dialog` set when this dialog took it.
    Dialog {
        tab: String,
        kind: String,
        message: String,
        accepted: bool,
        planned: Option<Answer>,
    },
    /// A dialog that opened while no command ran holds the tab. No session can read it, so the
    /// guard dismissed it unread.
    Held(String),
    /// The tab's renderer is gone, as when `--limit memory` kills it.
    Crashed(String),
}

/// Runs `command` with a guard answering dialogs in the session's browser, and lists in its
/// output the dialogs the guard answered.
pub(crate) fn guarded(
    context: &Context,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let before = context.record().ok().flatten();
    let (outcome, found) = if let Some(held) = &context.held {
        let mut found = before.map_or_default(|before| begin(&held.guard, before));
        let outcome = command();
        let during = held.guard.with(|guard| guard.shared().swap(None));
        found.extend(during.unwrap_or_default());
        held.detach();
        (outcome, found)
    } else {
        let guard = before.and_then(|before| guard::start(&before.ws_url, before.carried.dialog));
        let outcome = command();
        (
            outcome,
            guard.map_or_default(|guard| guard.stop().swap(None)),
        )
    };
    let used = found.iter().find_map(|found| match found {
        Found::Dialog { planned, .. } => planned.as_ref(),
        Found::Held(_) | Found::Crashed(_) => None,
    });
    if let (Some(used), Ok(Some(mut record))) = (used, context.record())
        && record.carried.dialog.as_ref() == Some(used)
    {
        record.carried.dialog = None;
        context.save(&record)?;
    }
    outcome.map(|output| mention(output, &found))
}

/// What the kept guard found since the last command, once it watches the record's browser and
/// takes the record's plan for this command.
fn begin(kept: &Kept, record: Record) -> Vec<Found> {
    let (url, plan) = (record.ws_url, record.carried.dialog);
    let first = plan.clone();
    let found = kept.on(
        &url,
        || guard::start(&url, first),
        |guard| guard.shared().swap(plan),
    );
    found.unwrap_or_default()
}

/// Adds what the guard found while the command ran to its output: a line each, the dialogs it
/// answered in `dialogs`, and the tabs that crashed in `crashed`.
fn mention(mut output: Output, found: &[Found]) -> Output {
    let (mut dialogs, mut crashed) = (Vec::new(), Vec::new());
    for each in found {
        let (line, dialog) = each.said();
        output.text = format!("{}\n{line}", output.text);
        dialogs.extend(dialog);
        if let Found::Crashed(tab) = each {
            crashed.push(short(tab));
        }
    }
    if let Some(fields) = output.json.as_object_mut() {
        if !dialogs.is_empty() {
            fields.insert("dialogs".to_owned(), dialogs.into());
        }
        if !crashed.is_empty() {
            fields.insert("crashed".to_owned(), crashed.into());
        }
    }
    output
}

impl Found {
    /// The line that says what the guard found, and its entry in the output's `dialogs`:
    /// none for a crashed tab, which `crashed` lists.
    fn said(&self) -> (String, Option<Value>) {
        let (tab, kind, message, accepted, planned) = match self {
            Self::Dialog {
                tab,
                kind,
                message,
                accepted,
                planned,
            } => (short(tab), kind, message, *accepted, planned),
            Self::Held(tab) => {
                let entry =
                    json!({"tab": short(tab), "type": null, "message": null, "accepted": false});
                let line = format!(
                    "tab {} was held, as by a dialog that opened between commands: dismissed it unread",
                    short(tab)
                );
                return (line, Some(entry));
            }
            Self::Crashed(tab) => return (format!("tab {} {CRASHED}", short(tab)), None),
        };
        let how = if accepted { "accepted" } else { "dismissed" };
        let hint = if accepted || planned.is_some() {
            ""
        } else {
            ACCEPT
        };
        let entry = json!({"tab": tab, "type": kind, "message": message, "accepted": accepted});
        (
            format!("dialog {kind} {message:?} {how}{hint}"),
            Some(entry),
        )
    }
}

const ACCEPT: &str = ": to accept it, run `stophium dialog accept` and repeat the action";
const CRASHED: &str =
    "crashed, as when `--limit memory` kills its renderer: `stophium reload` loads it again";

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
