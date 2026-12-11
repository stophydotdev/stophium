//! What a long-lived `batch` or `mcp` keeps from one command to the next: the DevTools
//! connection to the session's browser, with the isolated worlds it made, the dialog guard, the
//! network recorder and the watch that applies the session's overrides.
//! A plain command connects, starts a guard and makes a world each time; a held one pays for
//! them once while the browser and the page stay the same. Tab sessions still last one
//! command each.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Arc;

use crate::cdp::Connection;
use crate::commands::Output;
use crate::dialog;
use crate::failure::Result;
use crate::network;
use crate::overrides;
use crate::pool::{Job, Jobs};
use crate::session::{Record, Store};

#[derive(Default)]
pub(crate) struct Held {
    /// The kept connection, and the DevTools address it reaches.
    connection: RefCell<Option<(String, Connection)>>,
    pub(crate) guard: dialog::Kept,
    pub(crate) recorder: network::Kept,
    pub(crate) overrides: overrides::Kept,
    /// How many connections it opened: one per browser, while that browser stays up.
    opened: Cell<usize>,
    /// The browser context a pool's job keeps to; `None` for `batch` and `mcp`.
    pub(crate) within: Option<Within>,
}

/// What a pool's job keeps to: its browser context, which its browser's watch guards, and
/// records once a command of the job asks with `--capture`.
pub(crate) struct Within {
    /// The folder its recorder writes to and its reports read, in place of the session's.
    pub(crate) folder: PathBuf,
    /// What the jobs of its browser share with the watch.
    pub(crate) jobs: Arc<Jobs>,
    pub(crate) job: Arc<Job>,
}

impl Within {
    /// Runs `command` with the job's recorder on in its tabs once the job asked with `capture`
    /// patterns, then waits briefly for the requests they matched to finish.
    pub(crate) fn recorded(
        &self,
        capture: &[String],
        command: impl FnOnce() -> Result<Output>,
    ) -> Result<Output> {
        if capture.is_empty() {
            return command();
        }
        self.jobs.record(&self.job, capture);
        let outcome = command();
        network::settle(&self.job.recording, || self.jobs.runs());
        outcome
    }
}

impl Held {
    /// What a command keeps on `connection`, to the browser at `ws_url`.
    pub(crate) fn on(ws_url: String, connection: Connection) -> Self {
        Self {
            connection: RefCell::new(Some((ws_url, connection))),
            ..Self::default()
        }
    }

    /// What a pool's job keeps for all its commands, keeping to `within`.
    pub(crate) fn for_job(within: Within) -> Self {
        Self {
            within: Some(within),
            ..Self::default()
        }
    }

    /// The session's running browser, through the connection kept from an earlier command
    /// while it still reaches the browser the record names. What Chromium sent between
    /// commands is dropped, so each command starts as on a new connection. A browser that
    /// went away is found by the store, as by a plain command.
    pub(crate) fn running(
        &self,
        store: &Store,
        name: &str,
    ) -> Result<Option<(Record, Connection)>> {
        if let Some(record) = store.load(name)?
            && let Some((ws_url, connection)) = self.connection.borrow_mut().as_mut()
            && *ws_url == record.ws_url
            && connection.drain().is_ok()
        {
            return Ok(Some((record, connection.clone())));
        }
        let found = store.running(name)?;
        *self.connection.borrow_mut() = found
            .as_ref()
            .map(|(record, connection)| (record.ws_url.clone(), connection.clone()));
        self.opened
            .set(self.opened.get() + usize::from(found.is_some()));
        Ok(found)
    }

    /// Detaches the sessions the last command attached, as the end of a plain command does.
    /// No session of the kept connection stays on a tab between commands, so the page runs as
    /// between plain commands, and a guard that starts can dismiss a stuck tab's dialog: Chrome
    /// does that only while no DevTools session is attached to the tab.
    pub(crate) fn detach(&self) {
        if let Some((_, connection)) = self.connection.borrow_mut().as_mut() {
            connection.detach_all();
        }
    }

    #[cfg(test)]
    pub(crate) fn opened(&self) -> usize {
        self.opened.get()
    }
}

#[cfg(test)]
mod tests {
    use std::iter;
    use std::rc::Rc;
    use std::thread;
    use std::time::Duration;

    use rustix::process::{Pid, Signal, kill_process_group};

    use super::Held;
    use crate::batch;
    use crate::commands::Context;
    use crate::failure::{Code, Ran};
    use crate::testing::{self, Session, run};

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// A context on the session that keeps what `held` keeps, as `batch` and `mcp` do.
    fn held(session: &Session) -> (Rc<Held>, Context) {
        let held = Rc::new(Held::default());
        let context = Context {
            held: Some(Rc::clone(&held)),
            ..session.command()
        };
        (held, context)
    }

    #[test]
    fn a_kept_guard_answers_dialogs_during_and_between_commands() {
        let session = Session::open(concat!(
            "<p id=out>none</p>",
            "<button id=ask onclick=\"out.textContent = confirm('now?')\">ask</button>",
            "<button id=later onclick=\"setTimeout(() => out.textContent = confirm('later?'), 2000)\">",
            "later</button>",
        ));
        let (_held, context) = held(&session);
        run(&context, &["dialog", "accept"]).unwrap();
        run(&context, &["click", "#later"]).unwrap();
        thread::sleep(Duration::from_millis(3500));
        let between = run(&context, &["get", "text", "#out"]).unwrap().json;
        assert_eq!(between["value"], "false", "the plan is for commands only");
        assert_eq!(between["dialogs"][0]["message"], "later?");

        let asked = run(&context, &["click", "#ask"]).unwrap().json;
        assert_eq!(asked["dialogs"][0]["message"], "now?");
        assert_eq!(asked["dialogs"][0]["accepted"], true);
        assert_eq!(
            run(&context, &["get", "text", "#out"]).unwrap().text,
            "true"
        );
        let record = context.store.load("test").unwrap().unwrap();
        assert!(
            record.carried.dialogs.is_empty(),
            "a planned answer is used once"
        );
    }

    #[test]
    fn a_closed_tab_fails_clearly_and_a_crashed_browser_is_reconnected() {
        let session = Session::open("<p id=out>first</p>");
        let (held, context) = held(&session);
        let tabs = run(&context, &["tab", "list"]).unwrap().json;
        let first = tabs[0]["tab"].as_str().unwrap().to_owned();
        run(
            &context,
            &["tab", "new", "data:text/html,<p id=out>second</p>"],
        )
        .unwrap();
        let on_first = |words: &[&str]| argv(&[words, &["--tab", &first]].concat());
        let commands = [
            on_first(&["get", "text", "#out"]),
            on_first(&["tab", "close"]),
            on_first(&["get", "text", "#out"]),
        ];
        let ran = batch::run(&context, batch::parse(&commands).unwrap());
        assert_eq!(ran.outputs[0].text, "first");
        let closed = ran.failure.unwrap();
        assert_eq!((closed.code, closed.ran), (Code::NoTab, Ran::No));
        assert_eq!(
            run(&context, &["get", "text", "#out"]).unwrap().text,
            "second"
        );

        let pid = context.store.load("test").unwrap().unwrap().pid;
        kill_process_group(Pid::from_raw(pid).unwrap(), Signal::KILL).unwrap();
        let read = || {
            thread::sleep(Duration::from_millis(10));
            run(&context, &["get", "text", "#out"]).unwrap_err().code
        };
        let gone = iter::repeat_with(read)
            .take(100)
            .find(|code| *code != Code::Connection);
        assert_eq!(gone, Some(Code::NoSession));
        testing::open(&context, "<p id=out>again</p>");
        assert_eq!(
            run(&context, &["get", "text", "#out"]).unwrap().text,
            "again"
        );
        assert_eq!(held.opened(), 2);
    }
}
