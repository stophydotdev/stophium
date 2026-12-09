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

use std::cell::RefCell;
use std::fmt;

use serde_json::{Value, json};

use crate::carried::Answer;
use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::session::Record;
use crate::tab;
use guard::Guard;

/// A dialog the guard answered.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answered {
    tab: String,
    /// What the dialog was, or `None` for one that opened while no command ran: no session
    /// can read it, so the guard dismissed it unread.
    seen: Option<Seen>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    kind: String,
    message: String,
    accepted: bool,
    /// The answer `stophium dialog` set, when this dialog took it.
    planned: Option<Answer>,
}

/// The guard a long-lived `batch` or `mcp` keeps from one command to the next.
#[derive(Default)]
pub(crate) struct Kept(RefCell<Option<Guard>>);

impl Kept {
    /// What the guard answered since the last command, once it watches the record's browser
    /// and takes the record's plan for this command. A guard for another browser, or one that
    /// stopped, is replaced.
    fn begin(&self, record: Record) -> Vec<Answered> {
        let mut kept = self.0.borrow_mut();
        if let Some(stale) = kept.take_if(|guard| !guard.watches(&record.ws_url)) {
            stale.stop();
        }
        if kept.is_none() {
            *kept = Guard::start(record.ws_url, record.carried.dialog.clone());
        }
        let plan = record.carried.dialog;
        kept.as_ref().map_or_default(|guard| guard.swap(plan))
    }

    /// What the guard answered during the command. The plan was for the command only.
    fn end(&self) -> Vec<Answered> {
        self.0
            .borrow()
            .as_ref()
            .map_or_default(|guard| guard.swap(None))
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Some(guard) = self.0.get_mut().take() {
            guard.stop();
        }
    }
}

/// Runs `command` with a guard answering dialogs in the session's browser, and lists in its
/// output the dialogs the guard answered.
pub(crate) fn guarded(
    context: &Context,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let before = context.store.load(&context.session).ok().flatten();
    let (outcome, answered) = if let Some(held) = &context.held {
        let mut answered = before.map_or_default(|before| held.guard.begin(before));
        let outcome = command();
        answered.extend(held.guard.end());
        held.detach();
        (outcome, answered)
    } else {
        let guard = before.and_then(|before| Guard::start(before.ws_url, before.carried.dialog));
        let outcome = command();
        (outcome, guard.map_or_else(Vec::new, Guard::stop))
    };
    let used = answered
        .iter()
        .find_map(|dialog| dialog.seen.as_ref()?.planned.as_ref());
    if let (Some(used), Ok(Some(mut record))) = (used, context.store.load(&context.session))
        && record.carried.dialog.as_ref() == Some(used)
    {
        record.carried.dialog = None;
        context.store.save(&context.session, &record)?;
    }
    outcome.map(|output| mention(output, &answered))
}

impl fmt::Display for Answered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(seen) = &self.seen else {
            return write!(
                f,
                "tab {} was held, as by a dialog that opened between commands: dismissed it unread",
                tab::short(&self.tab)
            );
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
    fn json(&self) -> Value {
        let tab = tab::short(&self.tab);
        match &self.seen {
            Some(seen) => json!({
                "tab": tab, "type": seen.kind, "message": seen.message, "accepted": seen.accepted,
            }),
            None => json!({"tab": tab, "type": null, "message": null, "accepted": false}),
        }
    }
}

/// Adds the dialogs answered while the command ran to its output.
fn mention(mut output: Output, answered: &[Answered]) -> Output {
    if answered.is_empty() {
        return output;
    }
    for dialog in answered {
        output.text.push('\n');
        output.text.push_str(&dialog.to_string());
    }
    let list: Vec<Value> = answered.iter().map(Answered::json).collect();
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("dialogs".to_owned(), list.into());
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
    context.store.save(&context.session, &record)?;
    Ok(Output { text, json })
}
