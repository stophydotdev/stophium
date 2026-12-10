use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cdp::{Connection, Event};
use crate::tab;
use crate::testing::{Session, data_url, run, serve};

#[test]
fn alerts_are_accepted_and_a_confirm_is_dismissed() {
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
}

#[test]
fn a_dialog_between_commands_is_dismissed_by_the_next_command_and_a_loading_tab_is_none() {
    let session = Session::open(
        "<title>before</title><button>go</button>\
         <script>setTimeout(() => { alert('late'); document.title = 'after' }, 2000)</script>",
    );
    thread::sleep(Duration::from_millis(3500));
    let next = run(&session.context, &["snapshot"]).unwrap();
    assert!(next.text.contains("button \"go\""), "{}", next.text);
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
    session.eval("document.querySelector('a').click()");
    let closed = run(&session.context, &["close"]).unwrap();
    assert!(closed.json["dialogs"].is_null(), "{}", closed.text);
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
        tab::list(connection)
            .unwrap()
            .into_iter()
            .map(|tab| tab.title)
            .collect()
    };
    assert!(titles(&mut look).contains(&"opener".to_owned()));

    run(&session.context, &["snapshot"]).unwrap();
    assert!(titles(&mut look).contains(&"ran on".to_owned()));
}
