use std::rc::Rc;
use std::time::Duration;

use serde_json::json;

use crate::browser::tab;
use crate::cdp::{Connection, Event};
use crate::cli::carried::Answer;
use crate::cli::commands::{self, Context, Output};
use crate::cli::dialog::{guarded, pump};
use crate::cli::session::Record;
use crate::cli::testing::{Session, data_url, run, serve};
use crate::failure::Code;
use crate::poll;

/// A popup's page, on another site than the `data:` pages that open it, so it runs in a
/// renderer of its own; `/ask` asks at once.
fn pages(path: &str, _: u16) -> String {
    match path {
        "/ask" => "<script>document.title = prompt('popup')</script>",
        _ => "<title>idle</title>",
    }
    .to_owned()
}

fn record(session: &Session) -> Record {
    session.context.store.load("test").unwrap().unwrap()
}

/// A second DevTools connection to the session's browser, through which the test runs the
/// pages' own script while a command runs.
struct Look(Connection);

impl Look {
    fn new(session: &Session) -> Self {
        Self(Connection::open(&record(session).ws_url).unwrap())
    }

    /// Starts `script` in the tab `id` as a click on it would. It is not waited for: a popup it
    /// opens holds it until the guard lets the popup run.
    fn run(&mut self, id: &str, script: &str) {
        let session = self.0.attach(id).unwrap();
        let script = json!({"expression": script, "userGesture": true});
        self.0
            .send("Runtime.evaluate", script, Some(&session))
            .unwrap();
    }

    /// Opens a prompt in the tab `id` and returns once it shows, with the session that sees it.
    fn prompt(&mut self, id: &str, message: &str) -> String {
        let session = self.0.attach(id).unwrap();
        self.0
            .call("Page.enable", json!({}), Some(&session))
            .unwrap();
        let ask = format!("setTimeout(() => document.title = prompt('{message}'))");
        self.0
            .call(
                "Runtime.evaluate",
                json!({"expression": ask}),
                Some(&session),
            )
            .unwrap();
        let shown = |event: &Event| {
            event.method == "Page.javascriptDialogOpening"
                && event.session.as_deref() == Some(session.as_str())
        };
        self.0
            .wait_for(shown, Duration::from_secs(10), "a prompt")
            .unwrap();
        session
    }

    /// The id and title of the first tab whose address ends with `path`.
    fn tab(&mut self, path: &str) -> Option<(String, String)> {
        let tabs = tab::list(&mut self.0, None).unwrap();
        let found = tabs.into_iter().find(|tab| tab.url.ends_with(path))?;
        Some((found.id, found.title))
    }

    fn title(&mut self, id: &str) -> String {
        let tabs = tab::list(&mut self.0, None).unwrap();
        tabs.into_iter().find(|tab| tab.id == id).unwrap().title
    }
}

/// Reads the guard's connection, when the command has one, until `done` gives something.
fn settled<T>(mut done: impl FnMut() -> Option<T>) -> T {
    let read = || {
        pump(Duration::from_millis(20), || false);
        done()
    };
    poll::until(Duration::from_secs(10), Duration::from_millis(20), read).unwrap()
}

/// A prompt in another tab, as from its timer, while the command acts keeps its default
/// answer, and a popup the command's tab opens takes the plan, as does a prompt in that tab
/// during a timed wait. Plain commands and a kept guard alike.
#[test]
fn planned_answers_go_to_the_acting_tab_and_its_popups_only() {
    let port = serve(pages);
    let session = Session::open("<title>acting</title>");
    let acting = record(&session).tab.unwrap();
    run(
        &session.context,
        &["tab", "new", &data_url("<title>other</title>")],
    )
    .unwrap();
    let other = record(&session).tab.unwrap();
    let mut look = Look::new(&session);
    let on_acting = || Context {
        tab: Some(acting.clone()),
        ..session.command()
    };
    let held = Context {
        held: Some(Rc::default()),
        ..on_acting()
    };
    for (round, context) in [on_acting(), held].iter().enumerate() {
        run(context, &["dialog", "accept", "yes"]).unwrap();
        let popup = guarded(context, || {
            commands::current(context)?;
            let timer = format!("setTimeout(() => document.title = '{round} ' + prompt('timer'))");
            look.run(&other, &timer);
            look.run(&acting, &format!("open('http://localhost:{port}/ask')"));
            let answered = |(_, title): &(String, String)| matches!(title.as_str(), "yes" | "null");
            let popup = settled(|| look.tab("/ask").filter(answered));
            settled(|| (look.title(&other) != "other").then_some(()));
            Ok(Output::new("", json!(popup.0)))
        });
        let popup = popup.unwrap().json.as_str().unwrap().to_owned();
        assert_eq!(look.title(&popup), "yes", "the popup takes the plan");
        assert_eq!(
            look.title(&other),
            format!("{round} null"),
            "another tab is dismissed"
        );
        assert!(
            record(&session).carried.dialogs.is_empty(),
            "the popup took it"
        );
        look.0
            .call("Target.closeTarget", json!({"targetId": popup}), None)
            .unwrap();
        look.run(&other, "document.title = 'other'");

        let later = format!("later {round}");
        run(context, &["dialog", "accept", &later]).unwrap();
        look.run(
            &acting,
            "setTimeout(() => document.title = prompt('later'), 800)",
        );
        run(context, &["wait", "2500"]).unwrap();
        assert_eq!(
            look.title(&acting),
            later,
            "a timed wait answers in its tab"
        );
    }
}

/// The guard's answer to the command's tab is refused, as another client answered first,
/// while a prompt in its popup waits: the popup takes that answer, and the next stays planned.
#[test]
fn a_refused_planned_answer_goes_to_the_next_dialog_before_the_answer_after_it() {
    let port = serve(pages);
    let session = Session::open("<title>acting</title>");
    let acting = record(&session).tab.unwrap();
    let mut look = Look::new(&session);
    for answer in ["first", "second"] {
        run(&session.context, &["dialog", "accept", answer]).unwrap();
    }
    let context = session.command();
    let popup = guarded(&context, || {
        commands::current(&context)?;
        look.run(&acting, &format!("open('http://localhost:{port}/idle')"));
        let loaded = |(_, title): &(String, String)| title == "idle";
        let (popup, _) = settled(|| look.tab("/idle").filter(loaded));
        let first = look.prompt(&acting, "one");
        let answer = json!({"accept": true, "promptText": "look"});
        look.0
            .call("Page.handleJavaScriptDialog", answer, Some(&first))
            .unwrap();
        look.prompt(&popup, "two");
        settled(|| (look.title(&popup) != "idle").then_some(()));
        Ok(Output::new("", json!(popup)))
    });
    let popup = popup.unwrap().json;
    assert_eq!(look.title(popup.as_str().unwrap()), "first");
    let second = Answer {
        accept: true,
        text: Some("second".to_owned()),
    };
    assert_eq!(record(&session).carried.dialogs, [second]);
}

/// A timed wait gives the plan to the tab other commands pick: the one of its `--context`,
/// none for a `--tab` no tab matches, and the first once the last tab used closed.
#[test]
fn a_timed_wait_answers_in_the_tab_other_commands_pick() {
    let session = Session::open("<title>default</title>");
    let default = record(&session).tab.unwrap();
    run(&session.context, &["context", "new", "iso"]).unwrap();
    let iso = Context {
        within: Some("iso".to_owned()),
        ..session.command()
    };
    let isolated = iso.record().unwrap().unwrap().tab.unwrap();
    let mut look = Look::new(&session);
    let ask = |to: &mut Look, id: &str, name: &str| {
        let later = format!("setTimeout(() => document.title = '{name} ' + prompt('{name}'), 800)");
        to.run(id, &later);
    };
    run(&iso, &["dialog", "accept", "planned"]).unwrap();
    ask(&mut look, &default, "default");
    ask(&mut look, &isolated, "iso");
    run(&iso, &["wait", "2500"]).unwrap();
    let titles = [look.title(&default), look.title(&isolated)];
    assert_eq!(titles, ["default null", "iso planned"]);

    let blank = run(&session.context, &["--tab", "", "wait", "10"]).unwrap_err();
    assert_eq!(blank.code, Code::NoTab, "{blank}");

    run(&session.context, &["tab", "new"]).unwrap();
    let gone = record(&session).tab.unwrap();
    let tabs = tab::list(&mut look.0, None).unwrap();
    let gone = tabs.into_iter().find(|each| each.id == gone).unwrap();
    tab::close(&mut look.0, &gone).unwrap();
    run(&session.context, &["dialog", "accept", "fallback"]).unwrap();
    ask(&mut look, &default, "first");
    run(&session.context, &["wait", "2500"]).unwrap();
    assert_eq!(look.title(&default), "first fallback");
}

#[test]
fn dialog_clear_drops_the_planned_answers() {
    let session =
        Session::open("<button onclick=\"document.title = confirm('sure?')\">ask</button>");
    run(&session.context, &["dialog", "accept"]).unwrap();
    run(&session.context, &["dialog", "accept", "x"]).unwrap();
    let cleared = run(&session.context, &["dialog", "clear"]).unwrap();
    assert_eq!(cleared.json, json!({"planned": []}));
    assert!(record(&session).carried.dialogs.is_empty(), "none left");
    run(&session.context, &["click", "button"]).unwrap();
    let title = run(&session.context, &["get", "title"]).unwrap().text;
    assert_eq!(title, "false", "a confirm with no plan is dismissed");
}
