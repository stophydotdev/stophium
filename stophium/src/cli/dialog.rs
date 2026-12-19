//! A JavaScript dialog stops its page, every page sharing that page's renderer, and any
//! DevTools call waiting on them, until something answers it.

mod guard;
#[cfg(test)]
mod tests;

use serde_json::{Value, json};

use crate::browser::tab::short;
use crate::cli::carried::Answer;
use crate::cli::commands::{Context, Output};
use crate::cli::session::Record;
use crate::failure::Result;
pub(crate) use guard::{Kept, Rider, pump, ride, running};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    Dialog {
        tab: String,
        kind: String,
        message: String,
        accepted: bool,
        planned: bool,
    },
    Held(String),
    Crashed(String),
}

pub(crate) fn guarded(
    context: &Context,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let before = context.record().ok().flatten();
    let plan = before
        .as_ref()
        .map_or_default(|before| before.carried.dialogs.clone());
    let (outcome, found) = if let Some(held) = &context.held {
        let mut found = before.map_or_default(|before| begin(&held.guard, before));
        let outcome = command();
        let during = held.guard.with(|guard| guard.shared().swap(Vec::new()));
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

pub(crate) fn act_on(context: &Context, tab: &str) {
    if let Some(held) = &context.held {
        held.guard.with(|guard| guard.shared().act_on(tab));
    } else {
        guard::act_on(tab);
    }
}

fn begin(kept: &Kept, record: Record) -> Vec<Found> {
    let (url, plan) = (record.ws_url, record.carried.dialogs);
    let first = plan.clone();
    let found = kept.on(
        &url,
        || guard::start(&url, first),
        |guard| guard.shared().swap(plan),
    );
    found.unwrap_or_default()
}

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

pub(crate) fn plan(context: &Context, answer: Option<Answer>) -> Result<Output> {
    let (mut record, _) = crate::cli::commands::running(context)?;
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
