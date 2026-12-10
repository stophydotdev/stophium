//! Dialogs. A JavaScript dialog stops its page, every page sharing that page's renderer, and
//! any DevTools call waiting on them, until something answers it. With no daemon, every
//! command runs beside a guard: a second connection attached to every tab and popup that
//! accepts `alert` and `beforeunload`, and answers `confirm` and `prompt` as planned, or
//! dismisses them. A dialog that opened while no command ran is
//! dismissed unread by the next command's guard.

mod guard;
#[cfg(test)]
mod tests;

use serde_json::{Value, json};

use crate::carried::Answer;
use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::tab::short;
pub(crate) use guard::running;

/// What the guard found in a tab, by the tab's id.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// A dialog it answered, with the answer planned for it when this dialog took it.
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
    /// The tab's renderer is gone, as when it crashed or was killed.
    Crashed(String),
}

/// Runs `command` with a guard answering dialogs in the session's browser, and lists in its
/// output the dialogs the guard answered.
pub(crate) fn guarded(
    context: &Context,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let before = context.record().ok().flatten();
    if let Some(before) = before {
        guard::wait(before.carried.dialog);
    }
    let outcome = command();
    let found = guard::finish();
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
        let (tab, kind, message, accepted) = match self {
            Self::Dialog {
                tab,
                kind,
                message,
                accepted,
                ..
            } => (short(tab), kind, message, *accepted),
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
        let entry = json!({"tab": tab, "type": kind, "message": message, "accepted": accepted});
        (format!("dialog {kind} {message:?} {how}"), Some(entry))
    }
}

const CRASHED: &str = "crashed, or its renderer was killed: `stophium reload` loads it again";
