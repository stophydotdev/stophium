use std::thread;
use std::time::Duration;

use clap::Parser;

use super::{FlowCommand, run};
use crate::act::{self, ActCommand};
use crate::commands::{self, Context, Output};
use crate::dialog::guarded;
use crate::failure::Code;
use crate::read::{self, ReadCommand};
use crate::testing::{self, Session, options};

/// The `wait` arguments as the command line gives them.
#[derive(Parser)]
struct Line {
    #[command(subcommand)]
    command: FlowCommand,
}

fn flow(session: &Session, line: &[&str]) -> crate::failure::Result<Output> {
    let parsed = Line::try_parse_from(["stophium"].iter().chain(line)).unwrap();
    guarded(&session.context, || run(&session.context, parsed.command))
}

fn snapshot(session: &Session) -> String {
    let command = ReadCommand::Snapshot {
        interactive: true,
        max_chars: 10_000,
    };
    read::run(&session.context, command).unwrap().text
}

fn click(session: &Session, target: &str) -> Output {
    let command = ActCommand::Click {
        target: target.to_owned(),
    };
    guarded(&session.context, || act::run(&session.context, command)).unwrap()
}

#[test]
fn waits_end_when_their_condition_holds() {
    let session = Session::open(
        "<script>setTimeout(() => { document.body.insertAdjacentHTML('beforeend', \
         '<button id=late>Late</button><p>All set now</p>'); }, 400)</script>",
    );
    let shown = flow(&session, &["wait", "--ref", "#late"]).unwrap();
    assert_eq!(shown.text, "#late is visible");
    assert!(flow(&session, &["wait", "--text", "All  set"]).is_ok());
    assert!(flow(&session, &["wait", "--load", "networkidle"]).is_ok());
    assert!(flow(&session, &["wait", "--url", "data:**"]).is_ok());
    assert!(flow(&session, &["wait", "120"]).is_ok());
    let late = flow(&session, &["wait", "--text", "never", "--timeout", "300"]);
    assert_eq!(late.unwrap_err().code, Code::Timeout);
    assert!(Line::try_parse_from(["stophium", "wait", "100", "--text", "x"]).is_err());
}

/// A page on 127.0.0.1 with an iframe in its own process and one from another site, which
/// Chromium puts in a process of its own. `PORT` is the server's port.
const OUTER: &str = "<iframe id=near srcdoc=\"<button onclick='this.textContent = &quot;near clicked&quot;'>near</button>\"></iframe>\
    <iframe id=far src=http://localhost:PORT/inner></iframe>";
const INNER: &str = "<button onclick=\"this.textContent = 'far clicked'\">far</button>";

fn pages(path: &str, port: u16) -> String {
    if path.starts_with("/inner") {
        INNER.to_owned()
    } else {
        OUTER.replace("PORT", &port.to_string())
    }
}

#[test]
fn frames_are_read_and_clicked_in_process_and_out() {
    let session = Session::open("");
    let url = format!("http://127.0.0.1:{}/", testing::serve(pages));
    commands::open(&session.context, &url, &options(), Duration::ZERO).unwrap();
    let frames = snapshot(&session);
    let far = frames
        .lines()
        .filter(|line| line.ends_with("Iframe"))
        .nth(1)
        .and_then(|line| line.split(' ').next())
        .unwrap();
    for (frame, name, other) in [("#near", "near", "far"), (far, "far", "near")] {
        flow(&session, &["frame", frame]).unwrap();
        let text = snapshot(&session);
        assert!(text.contains(&format!("button \"{name}\"")), "{text}");
        assert!(!text.contains(&format!("button \"{other}")), "{text}");
        let button = text.lines().find(|line| line.contains("button")).unwrap();
        click(&session, button.split(' ').next().unwrap());
        assert!(snapshot(&session).contains(&format!("{name} clicked")));
        flow(&session, &["frame", "main"]).unwrap();
    }
    let main = snapshot(&session);
    assert!(
        main.contains("button \"near clicked\"") && main.contains("button \"far clicked\""),
        "the main frame shows both iframes' content: {main}"
    );
    flow(&session, &["frame", "#near"]).unwrap();
    session.eval("setTimeout(() => frameElement.remove()); 0");
    thread::sleep(Duration::from_millis(300));
    assert!(
        flow(&session, &["frame", "main"]).is_ok(),
        "main works after the frame is gone"
    );
    assert!(snapshot(&session).contains("Iframe"));
    let not_frame = flow(&session, &["frame", "body"]).unwrap_err();
    assert_eq!(not_frame.code, Code::NotEditable);
}

#[test]
fn dialogs_are_answered_so_the_page_never_hangs() {
    let session = Session::open(
        "<button id=alert onclick=\"alert('hi'); this.textContent = 'after'\">alert</button>\
         <button id=confirm onclick='this.textContent = confirm(\"sure?\")'>confirm</button>\
         <button id=prompt onclick='this.textContent = prompt(\"name?\")'>prompt</button>\
         <script>onbeforeunload = (event) => event.preventDefault()</script>",
    );
    let alerted = click(&session, "#alert");
    assert!(
        alerted.text.ends_with("dialog alert \"hi\" accepted"),
        "{}",
        alerted.text
    );
    let dismissed = click(&session, "#confirm");
    assert!(
        dismissed.text.contains("dismissed: to accept it"),
        "{}",
        dismissed.text
    );
    assert_eq!(dismissed.json["dialogs"][0]["type"], "confirm");
    flow(&session, &["dialog", "accept", "Ada"]).unwrap();
    click(&session, "#prompt");
    let text = snapshot(&session);
    assert!(
        text.contains("\"after\"") && text.contains("\"false\"") && text.contains("\"Ada\""),
        "{text}"
    );
    let record = session.context.store.load("test").unwrap().unwrap();
    assert_eq!(record.carried.dialog, None, "a planned answer is used once");

    let named = Context {
        store: session.context.store.clone(),
        session: "test".to_owned(),
        within: None,
        tab: record.tab,
        held: None,
        capture: Vec::new(),
        budget: std::rc::Rc::default(),
    };
    let command = ActCommand::Click {
        target: "#alert".to_owned(),
    };
    let by_tab = guarded(&named, || act::run(&named, command)).unwrap();
    assert!(
        by_tab.text.ends_with("dialog alert \"hi\" accepted"),
        "a guard on a tab named by --tab answers too: {}",
        by_tab.text
    );

    let next = testing::data_url("<title>next</title>");
    let left = commands::open(&session.context, &next, &options(), Duration::ZERO).unwrap();
    assert_eq!(left.json["title"], "next");
    assert_eq!(left.json["dialogs"][0]["type"], "beforeunload");
}
