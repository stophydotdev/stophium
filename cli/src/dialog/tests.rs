mod plan;

use std::rc::Rc;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::carried::Answer;
use crate::cdp::{Connection, Event};
use crate::commands::Context;
use crate::tab;
use crate::testing::{Session, data_url, run, serve};

/// A delete button that asks to confirm, then to type DELETE, as the `dialogs` eval page does;
/// it shows both answers. Plain commands and a kept guard, as `batch` and `mcp` hold, alike.
#[test]
fn planned_answers_go_in_order_and_the_last_holds_for_the_rest_of_the_action() {
    let session = Session::open(
        "<p id=out>none</p><button onclick=\"out.textContent = confirm('Delete?') + '|' + \
         prompt('Type DELETE to confirm')\">Delete</button>",
    );
    let held = Context {
        held: Some(Rc::default()),
        ..session.command()
    };
    for context in [session.command(), held] {
        let command = |words: &[&str]| run(&context, words).unwrap();
        let shown = || command(&["get", "text", "#out"]).text;
        let planned = || context.store.load("test").unwrap().unwrap().carried.dialogs;

        command(&["dialog", "accept"]);
        let queued = command(&["dialog", "accept", "DELETE"]);
        assert_eq!(queued.text, "planned, in order: accept, accept \"DELETE\"");
        assert_eq!(
            queued.json["planned"][1],
            json!({"accept": true, "text": "DELETE"})
        );
        let clicked = command(&["click", "button"]).json;
        assert_eq!(shown(), "true|DELETE", "{clicked}");
        let texts = clicked["dialogs"].as_array().unwrap().iter();
        let texts: Vec<_> = texts.map(|dialog| dialog.get("text")).collect();
        assert_eq!(texts, [None, Some(&json!("DELETE"))], "only a prompt's");
        assert!(planned().is_empty(), "every planned answer was taken");

        command(&["dialog", "accept", "both"]);
        command(&["click", "button"]);
        assert_eq!(
            shown(),
            "true|both",
            "a lone answer holds for every dialog of the action"
        );

        for words in [&["dismiss"][..], &["accept"], &["accept", "left"]] {
            command(&[&["dialog"], words].concat());
        }
        command(&["click", "button"]);
        assert_eq!(shown(), "false|");
        let left = Answer {
            accept: true,
            text: Some("left".to_owned()),
        };
        assert_eq!(planned(), [left], "an answer no dialog took stays planned");
        command(&["click", "button"]);
        assert_eq!(shown(), "true|left");
    }
}

#[test]
fn alerts_are_accepted_and_a_confirm_is_dismissed_unless_planned() {
    let session = Session::new();
    let page = data_url("<script>alert('welcome')</script><title>loaded</title>");
    let opened = run(&session.context, &["open", &page]).unwrap().json;
    assert_eq!(
        (&opened["started"], &opened["title"]),
        (&json!(true), &json!("loaded"))
    );
    assert_eq!(opened["dialogs"][0]["message"], "welcome");
    assert_eq!(opened["dialogs"][0]["tab"], opened["tab"]);

    let confirm = data_url("<script>document.title = confirm('sure?')</script>");
    let dismissed = run(&session.context, &["tab", "new", &confirm])
        .unwrap()
        .json;
    assert_eq!(dismissed["title"], "false");
    assert_eq!(dismissed["dialogs"][0]["type"], "confirm");
    run(&session.context, &["dialog", "accept"]).unwrap();
    let accepted = run(&session.context, &["tab", "new", &confirm])
        .unwrap()
        .json;
    assert_eq!(accepted["title"], "true");
    assert_eq!(accepted["dialogs"][0]["accepted"], true);
    let record = session.context.store.load("test").unwrap().unwrap();
    assert!(
        record.carried.dialogs.is_empty(),
        "a planned answer is used once"
    );
}

#[test]
fn a_dialog_between_commands_is_dismissed_by_the_next_command_and_a_loading_tab_is_none() {
    let session = Session::open(
        "<title>before</title><button>go</button>\
         <script>setTimeout(() => { alert('late'); document.title = 'after' }, 2000)</script>",
    );
    thread::sleep(Duration::from_millis(3500));
    let next = run(&session.context, &["snapshot"]).unwrap();
    assert!(next.text.contains("button go"), "{}", next.text);
    assert!(next.text.contains("dismissed it unread"), "{}", next.text);
    assert_eq!(next.json["dialogs"][0]["type"], Value::Null);
    assert_eq!(
        run(&session.context, &["get", "title"]).unwrap().text,
        "after"
    );
    assert!(run(&session.context, &["snapshot"]).unwrap().json["dialogs"].is_null());

    let port = serve(|path, _| {
        if path == "/hang" {
            thread::sleep(Duration::from_secs(600));
        }
        "<a href=/hang>hang</a>".to_owned()
    });
    run(
        &session.context,
        &["open", &format!("http://127.0.0.1:{port}/")],
    )
    .unwrap();
    run(&session.context, &["click", "a"]).unwrap();
    let closed = run(&session.context, &["close"]).unwrap();
    assert!(closed.json["dialogs"].is_null(), "{}", closed.text);
}

/// A page whose button opens a popup that alerts at once, then again three seconds later,
/// after the command that opened it has ended. The popup shares the opener's renderer, so the
/// late alert stops the opener too.
const OPENER: &str = "<title>opener</title><button onclick=pop()>pop</button><script>\
    function pop() { const popup = open(); popup.document.write(\"<title>popup</title><script>\
    alert('from the popup'); setTimeout(() => alert('late'), 3000)</\" + \"script>\"); \
    popup.document.close() }</script>";

#[test]
fn alerts_in_a_popup_are_answered_during_and_between_commands() {
    let session = Session::open(OPENER);
    let opener = session.scope().tab.short_id().to_owned();
    let clicked = run(&session.context, &["click", "button"]).unwrap();
    let dialogs = clicked.json["dialogs"].as_array().unwrap();
    assert_eq!(dialogs.len(), 1, "{}", clicked.text);
    assert_eq!(dialogs[0]["message"], "from the popup");
    assert_eq!(
        dialogs[0]["tab"], clicked.json["effect"]["tab"],
        "the popup"
    );

    thread::sleep(Duration::from_millis(4000));
    let next = run(&session.context, &["snapshot", "--tab", &opener]).unwrap();
    assert!(next.text.contains("button pop"), "{}", next.text);
    assert!(next.text.contains("dismissed it unread"), "{}", next.text);
}

/// A guard that is killed leaves a popup held at its start, and the opener waiting on it.
#[test]
fn a_popup_held_for_a_guard_that_was_killed_runs_at_the_next_command() {
    let session = Session::open(
        "<title>opener</title><script>function pop() { open(); document.title = 'ran on' }</script>",
    );
    let record = session.context.store.load("test").unwrap().unwrap();
    let mut killed = Connection::open(&record.ws_url).unwrap();
    let pages = json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
        "filter": [{"type": "page"}]});
    killed.call("Target.setAutoAttach", pages, None).unwrap();
    let opener = json!({"targetId": record.tab, "flatten": true});
    let opener = killed.call("Target.attachToTarget", opener, None).unwrap();
    let pop = json!({"expression": "pop()", "userGesture": true});
    killed
        .send("Runtime.evaluate", pop, opener["sessionId"].as_str())
        .unwrap();
    let held = |event: &Event| event.params["waitingForDebugger"] == true;
    killed
        .wait_for(held, Duration::from_secs(5), "popup")
        .unwrap();
    drop(killed);
    thread::sleep(Duration::from_millis(500));
    let mut look = Connection::open(&record.ws_url).unwrap();
    let titles = |connection: &mut Connection| -> Vec<String> {
        tab::list(connection, None)
            .unwrap()
            .into_iter()
            .map(|tab| tab.title)
            .collect()
    };
    assert!(titles(&mut look).contains(&"opener".to_owned()));

    run(&session.context, &["snapshot"]).unwrap();
    assert!(titles(&mut look).contains(&"ran on".to_owned()));
}
