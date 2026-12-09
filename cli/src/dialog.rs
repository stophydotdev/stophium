//! Dialogs. A JavaScript dialog stops the page, and with it any DevTools call waiting on the
//! page, until something answers it. Chromium only lets a session answer a dialog that opened
//! while it was attached, and with no daemon nothing stays attached between commands. So every
//! command runs beside a guard: a second session on the same tab that accepts `alert` and
//! `beforeunload`, and answers `confirm` and `prompt` the way `stophium dialog` set, or
//! dismisses them.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

use crate::carried::Answer;
use crate::cdp::{Connection, Event};
use crate::commands::{Context, Output};
use crate::failure::{Code, Result};
use crate::tab;

/// How long a command waits for its guard to attach. A tab that does not answer in this time
/// is likely held by a dialog that opened between commands, which no session can answer.
const READY_WAIT: Duration = Duration::from_secs(2);
/// How often the guard checks whether the command finished.
const POLL: Duration = Duration::from_millis(25);

/// A dialog the guard answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answered {
    pub(crate) kind: String,
    pub(crate) message: String,
    pub(crate) accepted: bool,
    /// The answer `stophium dialog` set, when this dialog took it.
    pub(crate) planned: Option<Answer>,
}

/// Runs `command` with a guard answering dialogs on the session's tab, and lists in its output
/// the dialogs the guard answered.
pub(crate) fn guarded(
    context: &Context,
    command: impl FnOnce() -> Result<Output>,
) -> Result<Output> {
    let guard = Guard::start(context);
    let outcome = command();
    let answered = guard.map_or_else(Vec::new, Guard::stop);
    let used = answered.iter().find_map(|dialog| dialog.planned.as_ref());
    if let (Some(used), Ok(Some(mut record))) = (used, context.store.load(&context.session))
        && record.carried.dialog.as_ref() == Some(used)
    {
        record.carried.dialog = None;
        context.store.save(&context.session, &record)?;
    }
    outcome.map(|output| mention(output, &answered))
}

struct Guard {
    stop: Arc<AtomicBool>,
    worker: JoinHandle<Vec<Answered>>,
}

impl Guard {
    /// A guard on the tab the command will use, once it is attached; `None` when the session
    /// has no browser yet or the tab does not answer.
    fn start(context: &Context) -> Option<Self> {
        let record = context.store.load(&context.session).ok()??;
        let job = Job {
            ws_url: record.ws_url,
            wanted: context.tab.clone(),
            last: record.tab,
            plan: record.carried.dialog,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, attached) = mpsc::channel();
        let stopped = Arc::clone(&stop);
        let worker = thread::spawn(move || watch(job, &stopped, &ready));
        if attached.recv_timeout(READY_WAIT) == Ok(true) {
            Some(Self { stop, worker })
        } else {
            stop.store(true, Ordering::SeqCst);
            None
        }
    }

    fn stop(self) -> Vec<Answered> {
        self.stop.store(true, Ordering::SeqCst);
        self.worker.join().unwrap_or_default()
    }
}

/// What a guard needs: the browser, the tab the command picks, and the planned answer.
struct Job {
    ws_url: String,
    wanted: Option<String>,
    last: Option<String>,
    plan: Option<Answer>,
}

/// Attaches to the tab, says so on `ready`, then answers each dialog until `stop` is set or
/// the browser goes away.
fn watch(mut job: Job, stop: &AtomicBool, ready: &Sender<bool>) -> Vec<Answered> {
    let attach = |connection: &mut Connection| {
        let tabs = tab::list(connection)?;
        let chosen = tab::pick(&tabs, job.wanted.as_deref(), job.last.as_deref())?;
        tab::attach(connection, &chosen)
    };
    let attached = Connection::open(&job.ws_url)
        .and_then(|mut connection| Ok((attach(&mut connection)?, connection)));
    let Ok((attached, mut connection)) = attached else {
        ready.send(false).ok();
        return Vec::new();
    };
    ready.send(true).ok();
    let mut answered = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        let opened = |event: &Event| {
            event.method == "Page.javascriptDialogOpening"
                && event.session.as_deref() == Some(&attached.session)
        };
        match connection.wait_for(opened, POLL, "dialog") {
            Ok(event) => answered.extend(answer(
                &mut connection,
                &attached.session,
                &event.params,
                &mut job.plan,
            )),
            Err(failure) if failure.code == Code::Timeout => {}
            Err(_) => break,
        }
    }
    answered
}

/// Accepts `alert` and `beforeunload`; answers `confirm` and `prompt` with the plan, once, or
/// dismisses them. `None` when Chromium refused the answer, as when another client answered
/// first; the plan is then kept for the next dialog.
fn answer(
    connection: &mut Connection,
    session: &str,
    dialog: &Value,
    plan: &mut Option<Answer>,
) -> Option<Answered> {
    let text = |name: &str| {
        dialog
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let kind = text("type");
    let planned = matches!(kind.as_str(), "confirm" | "prompt")
        .then(|| plan.take())
        .flatten();
    let accepted = planned.as_ref().map_or(
        matches!(kind.as_str(), "alert" | "beforeunload"),
        |chosen| chosen.accept,
    );
    let typed = planned
        .as_ref()
        .and_then(|chosen| chosen.text.clone())
        .unwrap_or_else(|| text("defaultPrompt"));
    let handled = connection.call(
        "Page.handleJavaScriptDialog",
        json!({"accept": accepted, "promptText": typed}),
        Some(session),
    );
    if handled.is_err() {
        *plan = planned.or_else(|| plan.take());
        return None;
    }
    Some(Answered {
        kind,
        message: text("message"),
        accepted,
        planned,
    })
}

impl fmt::Display for Answered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let how = if self.accepted {
            "accepted"
        } else {
            "dismissed"
        };
        write!(f, "dialog {} {:?} {how}", self.kind, self.message)?;
        if !self.accepted && self.planned.is_none() {
            f.write_str(": to accept it, run `stophium dialog accept` and repeat the action")?;
        }
        Ok(())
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
    let list: Vec<Value> = answered
        .iter()
        .map(|dialog| json!({"type": dialog.kind, "message": dialog.message, "accepted": dialog.accepted}))
        .collect();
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
