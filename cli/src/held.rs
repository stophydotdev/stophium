//! What a long-lived `batch` or `mcp` keeps from one command to the next: the DevTools
//! connection to the session's browser, with the isolated worlds it made, the dialog guard and
//! the network recorder.
//! A plain command connects, starts a guard and makes a world each time; a held one pays for
//! them once while the browser and the page stay the same. Tab sessions still last one
//! command each.

use std::cell::{Cell, RefCell};

use crate::cdp::Connection;
use crate::dialog;
use crate::failure::Result;
use crate::network;
use crate::session::{Record, Store};

#[derive(Default)]
pub(crate) struct Held {
    /// The kept connection, and the DevTools address it reaches.
    connection: RefCell<Option<(String, Connection)>>,
    pub(crate) guard: dialog::Kept,
    pub(crate) recorder: network::Kept,
    /// How many connections it opened: one per browser, while that browser stays up.
    opened: Cell<usize>,
}

impl Held {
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
    fn opened(&self) -> usize {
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
    use crate::allow;
    use crate::batch::{self, Line};
    use crate::commands::{self, Context, Output};
    use crate::failure::{Code, Failure, Ran, Result};
    use crate::testing::{Session, data_url, options};

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// A context on the session that keeps what `held` keeps, as `batch` and `mcp` do.
    fn held(session: &Session) -> (Rc<Held>, Context) {
        let held = Rc::new(Held::default());
        let context = Context {
            store: session.context.store.clone(),
            session: session.context.session.clone(),
            within: None,
            tab: None,
            held: Some(Rc::clone(&held)),
            capture: Vec::new(),
            budget: Rc::default(),
        };
        (held, context)
    }

    fn run(context: &Context, words: &[&str]) -> Result<Output> {
        allow::run(Line::parse(&argv(words))?.command, context)
    }

    #[test]
    fn a_batch_keeps_one_connection_for_all_its_commands() {
        let session = Session::open(
            "<p id=out>waiting</p><button onclick=\"out.textContent = 'clicked'\">go</button>",
        );
        let (held, context) = held(&session);
        let commands = [
            argv(&["get", "text", "#out"]),
            argv(&["click", "button"]),
            argv(&["get", "text", "#out"]),
            argv(&["snapshot", "-i"]),
        ];
        let ran = batch::run(&context, batch::parse(&commands).unwrap());
        assert!(ran.failure.is_none(), "{:?}", ran.failure);
        assert_eq!(ran.outputs[0].text, "waiting");
        assert_eq!(ran.outputs[2].text, "clicked");
        let again = batch::run(&context, batch::parse(&commands[2..3]).unwrap());
        assert_eq!(again.outputs[0].text, "clicked");
        commands::open(
            &context,
            &data_url("<p id=out>next page</p>"),
            &options(),
            Duration::ZERO,
        )
        .unwrap();
        let next = batch::run(&context, batch::parse(&commands[2..3]).unwrap());
        assert_eq!(next.outputs[0].text, "next page", "{:?}", next.failure);
        assert_eq!(held.opened(), 1);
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
        let between = run(&context, &["get", "text", "#out"]).unwrap();
        assert_eq!(
            between.json["value"], "false",
            "the plan is for commands only"
        );
        assert_eq!(between.json["dialogs"][0]["message"], "later?");

        let asked = run(&context, &["click", "#ask"]).unwrap();
        assert_eq!(asked.json["dialogs"][0]["message"], "now?");
        assert_eq!(asked.json["dialogs"][0]["accepted"], true);
        let read = run(&context, &["get", "text", "#out"]).unwrap();
        assert_eq!(read.text, "true");
        let record = context.store.load("test").unwrap().unwrap();
        assert_eq!(record.carried.dialog, None, "a planned answer is used once");
    }

    #[test]
    fn a_closed_tab_fails_clearly_and_a_crashed_browser_is_reconnected() {
        let session = Session::open("<p id=out>first</p>");
        let (held, context) = held(&session);
        let tabs = run(&context, &["tab", "list"]).unwrap().json;
        let first = tabs[0]["tab"].as_str().unwrap().to_owned();
        run(&context, &["tab", "new", &data_url("<p id=out>second</p>")]).unwrap();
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
            run(&context, &["get", "text", "#out"]).unwrap_err()
        };
        let dying = |failure: &Failure| failure.code == Code::Connection;
        let gone = iter::repeat_with(read)
            .take(100)
            .find(|failure| !dying(failure));
        assert_eq!(gone.map(|failure| failure.code), Some(Code::NoSession));
        commands::open(
            &context,
            &data_url("<p id=out>again</p>"),
            &options(),
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(
            run(&context, &["get", "text", "#out"]).unwrap().text,
            "again"
        );
        assert_eq!(held.opened(), 2);
    }
}
