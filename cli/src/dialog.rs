//! Dialogs. A JavaScript dialog stops its page, every page sharing that page's renderer, and
//! any DevTools call waiting on them, until something answers it. With no daemon, every
//! command runs beside a guard: a second connection attached to every tab and popup that
//! accepts `alert` and `beforeunload`, and answers `confirm` and `prompt` the way
//! `stophium dialog` planned, in order, in the tab the command acts on and the tabs it opened,
//! or dismisses them. A dialog that opened while no command ran is dismissed unread by the
//! next command's guard. A long-lived `batch` or `mcp` keeps one guard for all its commands
//! instead: it answers dialogs between commands too, without the plan, and the next command
//! that calls a page lists them.

mod guard;
#[cfg(test)]
mod tests;

use serde_json::{Value, json};

use crate::carried::Answer;
use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::held::Held;
use crate::session::Record;
use crate::tab::short;
pub(crate) use guard::{Dialogs, Kept, Rider, Shared, pump, ride, running};

/// What the guard found in a tab, by the tab's id.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// A dialog it answered, and whether it took an answer `stophium dialog` planned.
    Dialog {
        tab: String,
        kind: String,
        message: String,
        accepted: bool,
        planned: bool,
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
    let plan = before
        .as_ref()
        .map_or_default(|before| before.carried.dialogs.clone());
    let (outcome, found) = if let Some(held) = &context.held {
        let mut found = before.map_or_default(|before| begin(held, before));
        let outcome = command();
        let during = match &held.within {
            Some(within) => Some(within.job.dialogs.swap(Vec::new())),
            None => held.guard.with(|guard| guard.shared().swap(Vec::new())),
        };
        found.extend(during.unwrap_or_default());
        held.detach();
        (outcome, found)
    } else {
        if before.is_some() {
            guard::wait(plan.clone());
        }
        let outcome = command();
        (outcome, guard::finish())
    };
    let planned = |each: &&Found| matches!(each, Found::Dialog { planned: true, .. });
    let taken = found.iter().filter(planned).count();
    if taken > 0
        && let Ok(Some(mut record)) = context.record()
        && record.carried.dialogs == plan
    {
        record.carried.dialogs.drain(..taken.min(plan.len()));
        context.save(&record)?;
    }
    outcome.map(|output| mention(output, &found))
}

/// Lets the plan answer the confirms and prompts of `tab`, the tab the command acts on, and of
/// the tabs it opens. Those of other tabs are dismissed as if nothing were planned.
pub(crate) fn act_on(context: &Context, tab: &str) {
    match context.held.as_deref() {
        Some(Held {
            within: Some(within),
            ..
        }) => within.job.dialogs.act_on(tab),
        Some(held) => drop(held.guard.with(|guard| guard.shared().act_on(tab))),
        None => guard::act_on(tab),
    }
}

/// What the kept guard found since the last command, once it watches the record's browser, and
/// takes the record's plan for this command. A pool's job uses its browser's guard.
fn begin(held: &Held, record: Record) -> Vec<Found> {
    let (url, plan) = (record.ws_url, record.carried.dialogs);
    if let Some(within) = &held.within {
        return within.job.dialogs.swap(plan);
    }
    let first = plan.clone();
    let found = held.guard.on(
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
            } => (short(tab), kind, message, *accepted, *planned),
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
        let hint = if accepted || planned { "" } else { ACCEPT };
        let entry = json!({"tab": tab, "type": kind, "message": message, "accepted": accepted});
        (
            format!("dialog {kind} {message:?} {how}{hint}"),
            Some(entry),
        )
    }
}

const ACCEPT: &str = ": plan one `stophium dialog accept [text]` per dialog, in order, then repeat \
    the action; plans answer the tab it acts on and the popups it opens";
const CRASHED: &str =
    "crashed, as when `--limit memory` kills its renderer: `stophium reload` loads it again";

/// Plans `answer` for the confirm or prompt after those already planned, or with `None` drops
/// every planned answer, and lists those left.
pub(crate) fn plan(context: &Context, answer: Option<Answer>) -> Result<Output> {
    let (mut record, _) = crate::commands::running(context)?;
    let Some(answer) = answer else {
        record.carried.dialogs.clear();
        context.save(&record)?;
        let text = "planned: none, so confirms and prompts are dismissed".to_owned();
        return Ok(Output {
            text,
            json: json!({"planned": []}),
        });
    };
    let (accept, text) = (answer.accept, answer.text.clone());
    record.carried.dialogs.push(answer);
    context.save(&record)?;
    let planned = &record.carried.dialogs;
    let said = planned.iter().map(|each| match (each.accept, &each.text) {
        (true, Some(typed)) => format!("accept {typed:?}"),
        (true, None) => "accept".to_owned(),
        (false, _) => "dismiss".to_owned(),
    });
    let said: Vec<String> = said.collect();
    Ok(Output {
        text: format!("planned, in order: {}", said.join(", ")),
        json: json!({"accept": accept, "text": text, "planned": planned}),
    })
}
