use std::thread;
use std::time::Duration;

use crate::allow::Capability;
use crate::commands::{Context, open};
use crate::failure::{Code, Ran};
use crate::testing::run;
use crate::testing::{self, Session, options};

fn snapshot(session: &Session) -> String {
    run(&session.context, &["snapshot", "-i"]).unwrap().text
}

#[test]
fn waits_end_when_their_condition_holds() {
    let session = Session::open(
        "<script>setTimeout(() => { document.body.insertAdjacentHTML('beforeend', \
         '<button id=late>Late</button><p>All set now</p>'); }, 400)</script>",
    );
    let shown = run(&session.context, &["wait", "--ref", "#late"]).unwrap();
    assert_eq!(shown.text, "ok");
    assert_eq!(shown.json["waited"], "#late is visible");
    assert!(run(&session.context, &["wait", "--text", "All  set"]).is_ok());
    assert!(run(&session.context, &["wait", "--load", "networkidle"]).is_ok());
    assert!(run(&session.context, &["wait", "--url", "data:**"]).is_ok());
    assert!(run(&session.context, &["wait", "120"]).is_ok());
    let late = run(
        &session.context,
        &["wait", "--text", "never", "--timeout", "300"],
    );
    assert_eq!(late.unwrap_err().code, Code::Timeout);
    let both = run(&session.context, &["wait", "100", "--text", "x"]).unwrap_err();
    assert_eq!(both.code, Code::Usage);
    let script = run(&session.context, &["wait", "--fn", "true"]).unwrap_err();
    assert_eq!(script.code, Code::Denied, "a script needs --allow eval");
}

#[test]
fn a_script_wait_ends_once_the_script_is_truthy() {
    let page = "<script>setTimeout(() => window.ready = 'yes', 300)</script>";
    let session = Session::allowing(&[Capability::Eval], &testing::data_url(page));
    let wait = |words: &[&str]| run(&session.context, &[&["wait", "--fn"], words].concat());
    let ready = wait(&["window.ready"]).unwrap();
    assert_eq!(ready.text, "`window.ready` returned yes");
    let never = wait(&["Number.NaN", "--timeout", "300"]).unwrap_err();
    assert_eq!((never.code, never.ran), (Code::Timeout, Ran::No));
    let thrown = wait(&["missing.value"]).unwrap_err();
    assert_eq!((thrown.code, thrown.ran), (Code::Usage, Ran::Yes));
}

/// A page on 127.0.0.1 with an iframe in its own process and one from another site, which
/// Chromium puts in a process of its own.
fn pages(path: &str, port: u16) -> String {
    if path.starts_with("/inner") {
        return "<button onclick=\"this.textContent = 'far clicked'\">far</button>".to_owned();
    }
    format!(
        "<iframe id=near srcdoc=\"<button onclick='this.textContent = &quot;near clicked&quot;'>near</button>\"></iframe>\
         <iframe id=far src=http://localhost:{port}/inner></iframe>"
    )
}

#[test]
fn frames_are_read_and_clicked_in_process_and_out() {
    let session = Session::new();
    let url = format!("http://127.0.0.1:{}/", testing::serve(pages));
    open(&session.context, &url, &options(), Duration::ZERO).unwrap();
    let frames = snapshot(&session);
    let iframes = frames.lines().filter(|line| line.ends_with("Iframe"));
    let far = iframes
        .map(|line| line.split(' ').next().unwrap())
        .nth(1)
        .unwrap();
    for (frame, name, other) in [("#near", "near", "far"), (far, "far", "near")] {
        run(&session.context, &["frame", frame]).unwrap();
        let text = snapshot(&session);
        let own = format!("button {name}");
        assert!(text.lines().any(|line| line.ends_with(&own)), "{text}");
        assert!(!text.contains(&format!("button {other}")), "{text}");
        let button = text.lines().find(|line| line.contains("button")).unwrap();
        run(
            &session.context,
            &["click", button.split(' ').next().unwrap()],
        )
        .unwrap();
        assert!(snapshot(&session).contains(&format!("{name} clicked")));
        run(&session.context, &["frame", "main"]).unwrap();
    }
    let main = snapshot(&session);
    let both = main.contains("button near clicked") && main.contains("button far clicked");
    assert!(both, "the main frame shows both iframes' content: {main}");
    run(&session.context, &["frame", "#near"]).unwrap();
    session.eval("setTimeout(() => frameElement.remove()); 0");
    thread::sleep(Duration::from_millis(300));
    let back = run(&session.context, &["frame", "main"]);
    assert!(back.is_ok(), "main works after the frame is gone");
    assert!(snapshot(&session).contains("Iframe"));
    assert_eq!(
        run(&session.context, &["frame", "body"]).unwrap_err().code,
        Code::NotEditable
    );
}

#[test]
fn dialogs_are_answered_so_the_page_never_hangs() {
    let session = Session::open(
        "<button id=alert onclick=\"alert('hi'); this.textContent = 'after'\">alert</button>\
         <button id=confirm onclick='this.textContent = confirm(\"sure?\")'>confirm</button>\
         <button id=prompt onclick='this.textContent = prompt(\"name?\")'>prompt</button>\
         <script>onbeforeunload = (event) => event.preventDefault()</script>",
    );
    let alerted = run(&session.context, &["click", "#alert"]).unwrap().text;
    assert!(
        alerted.ends_with("dialog alert \"hi\" accepted"),
        "{alerted}"
    );
    let dismissed = run(&session.context, &["click", "#confirm"]).unwrap();
    assert!(
        dismissed
            .text
            .contains("dismissed: plan one answer per dialog, in order"),
        "{}",
        dismissed.text
    );
    assert_eq!(dismissed.json["dialogs"][0]["type"], "confirm");
    run(&session.context, &["dialog", "accept", "Ada"]).unwrap();
    let prompted = run(&session.context, &["click", "#prompt"]).unwrap();
    let with = "dialog prompt \"name?\" accepted with \"Ada\"";
    assert!(prompted.text.ends_with(with), "{}", prompted.text);
    assert_eq!(prompted.json["dialogs"][0]["text"], "Ada");
    let text = snapshot(&session);
    let answered = ["button after", "button false", "button Ada"]
        .iter()
        .all(|seen| text.lines().any(|line| line.ends_with(seen)));
    assert!(answered, "{text}");
    let record = session.context.store.load("test").unwrap().unwrap();
    assert!(
        record.carried.dialogs.is_empty(),
        "a planned answer is used once"
    );

    let named = Context {
        tab: record.tab,
        ..session.command()
    };
    let click = || {
        crate::act::run(
            &named,
            crate::act::ActCommand::Click {
                target: "#alert".into(),
            },
        )
    };
    let by_tab = crate::dialog::guarded(&named, click).unwrap().text;
    assert!(
        by_tab.ends_with("dialog alert \"hi\" accepted"),
        "a guard on a tab named by --tab answers too: {by_tab}"
    );

    let next = testing::data_url("<title>next</title>");
    let left = open(&session.context, &next, &options(), Duration::ZERO).unwrap();
    assert_eq!(left.json["title"], "next");
    assert_eq!(left.json["dialogs"][0]["type"], "beforeunload");
}
