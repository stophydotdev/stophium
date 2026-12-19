mod shadow;

use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cli::allow::Capability;
use crate::cli::testing::{Session, data_url, run};
use crate::failure::Code;

/// Logs the events detection scripts read to `<html data-log>` as JSON, which the tests read
/// from their isolated world. `previous` is the type of the event logged just before.
const LOG: &str = "<script>const root = document.documentElement, log = []; let previous = '';
  for (const type of ['mousemove', 'wheel', 'scroll', 'pointerdown', 'mousedown', 'click', 'focus',
    'keydown', 'keyup', 'input', 'change'])
    addEventListener(type, (e) => {
      log.push({type, previous, target: e.target.id ?? '', x: e.clientX, y: e.clientY, trusted: e.isTrusted,
        pressure: e.pressure, key: e.key, delta: e.deltaY, at: e.timeStamp, input: e.inputType});
      previous = type;
      root.dataset.log = JSON.stringify(log);
    }, true);</script>";

/// The events of type `kind` the page logged, oldest first.
fn events(session: &Session, kind: &str) -> Vec<Value> {
    let log = session.eval("document.documentElement.dataset.log ?? '[]'");
    let log: Vec<Value> = serde_json::from_str(log.as_str().unwrap()).unwrap();
    log.into_iter()
        .filter(|event| event["type"] == kind)
        .collect()
}

#[test]
fn clicks_and_wheels_reach_the_page_as_a_persons_do() {
    let session = Session::open(&format!(
        "{LOG}<button id=wide style='margin:40px;width:200px;height:60px'>wide</button>\
         <div style=height:3000px></div><button id=far onclick='this.textContent = scrollY > 0'>far</button>"
    ));
    let window = session.eval(
        "[outerWidth - screen.availWidth, outerHeight - screen.availHeight, screenX - screen.availLeft,
          screenY - screen.availTop, screen.width, screen.height, screen.height - screen.availHeight,
          document.hasFocus()]",
    );
    let maximized = json!([0, 0, 0, 0, 1920, 1080, 48, true]);
    assert_eq!(
        window, maximized,
        "maximized above a taskbar on a common screen, focused"
    );

    let clicked = run(&session.context, &["click", "#far"]).unwrap().text;
    assert!(
        clicked.starts_with("ok\n\npage changed: 1 changed"),
        "{clicked}"
    );
    assert_eq!(
        session.eval("document.querySelector('#far').textContent"),
        "true"
    );
    let moves = events(&session, "mousemove");
    assert!(!moves.is_empty() && moves.iter().all(|event| event["trusted"] == true));
    assert_eq!(events(&session, "click")[0]["trusted"], true);
    let wheels = events(&session, "wheel");
    assert!(!wheels.is_empty() && wheels.iter().all(|wheel| wheel["delta"] == 100.0));
    let first_wheel = wheels[0]["at"].as_f64();
    let scrolls = events(&session, "scroll");
    assert!(
        scrolls
            .iter()
            .all(|scroll| scroll["at"].as_f64() > first_wheel),
        "{scrolls:?}"
    );
    let record = session.context.store.load("test").unwrap().unwrap();
    assert!(
        record.carried.mouse.is_some(),
        "the mouse is kept for the next command"
    );

    let before = session.eval("scrollY").as_f64().unwrap();
    assert!(
        before > 1_000.0,
        "the click scrolled the button into view: {before}"
    );
    run(&session.context, &["scroll", "up", "600"]).unwrap();
    let scrolled = (0..40).any(|_| {
        thread::sleep(Duration::from_millis(50));
        session.eval("scrollY").as_f64() < Some(before - 500.0)
    });
    assert!(scrolled, "the wheel scrolls the page back up");

    for _ in 0..5 {
        run(&session.context, &["click", "#wide"]).unwrap();
    }
    let edges = session.eval(
        "(box => [box.left, box.right, box.top, box.bottom])(document.querySelector('#wide').getBoundingClientRect())",
    );
    let edge = |index: usize| edges[index].as_f64().unwrap();
    let downs: Vec<Value> = events(&session, "pointerdown")
        .into_iter()
        .filter(|down| down["target"] == "wide")
        .collect();
    assert_eq!(downs.len(), 5);
    for down in &downs {
        let (x, y) = (down["x"].as_f64().unwrap(), down["y"].as_f64().unwrap());
        assert!(x.fract() == 0.0 && y.fract() == 0.0, "{down}");
        assert!(
            (edge(0)..edge(1)).contains(&x) && (edge(2)..edge(3)).contains(&y),
            "{down}"
        );
        assert_eq!(down["pressure"], 0.5, "a pressed mouse button reads 0.5");
        assert_eq!(down["previous"], "mousemove", "a move comes first: {down}");
    }
    let mut spots: Vec<String> = downs
        .iter()
        .map(|down| format!("{},{}", down["x"], down["y"]))
        .collect();
    spots.dedup();
    assert!(spots.len() > 1, "five presses on one pixel: {spots:?}");
}

#[test]
fn fields_are_clicked_into_filled_in_one_piece_and_typed_key_by_key() {
    let session = Session::open(&format!(
        "{LOG}<input id=name value=old><textarea id=notes></textarea>\
         <input id=decoy onfocus=\"document.querySelector('#next').focus()\"><input id=next>"
    ));
    let value = |id: &str| session.eval(&format!("document.querySelector('#{id}').value"));
    run(&session.context, &["fill", "#name", "Ada"]).unwrap();
    assert_eq!(value("name"), "Ada");
    let focus = || {
        events(&session, "focus")
            .into_iter()
            .filter(|event| event["target"] == "name")
    };
    assert_eq!(focus().next().unwrap()["previous"], "mousedown");
    let downs = events(&session, "keydown");
    let keys: Vec<&str> = downs
        .iter()
        .filter_map(|down| down["key"].as_str())
        .collect();
    assert_eq!(keys, ["Control", "a"], "select all, then insert");
    let inputs = events(&session, "input");
    assert_eq!(inputs.len(), 1, "one input for the whole value");
    assert_eq!(
        (&inputs[0]["input"], &inputs[0]["trusted"]),
        (&json!("insertText"), &json!(true))
    );

    run(&session.context, &["type", "#name", "!"]).unwrap();
    assert_eq!(
        focus().count(),
        1,
        "a field that has the focus is not clicked again"
    );
    run(&session.context, &["type", "#notes", "Hi!"]).unwrap();
    run(&session.context, &["press", "Enter"]).unwrap();
    assert_eq!(
        (value("name"), value("notes")),
        ("Ada!".into(), "Hi!\n".into())
    );
    let typed = events(&session, "keydown");
    let trusted = typed.iter().all(|down| down["trusted"] == true);
    assert!(trusted && typed.last().unwrap()["key"] == "Enter");

    let stolen = run(&session.context, &["fill", "#decoy", "x"]).unwrap_err();
    assert_eq!(stolen.code, Code::Covered, "{stolen}");
    assert_eq!(
        value("next"),
        "",
        "text never goes into the field that took the focus"
    );
}

#[test]
fn blocked_actions_name_what_blocks_them_and_check_ticks_once() {
    let session = Session::open(
        "<button id=under>under</button><button id=off disabled>off</button>\
         <button id=gone style=display:none>gone</button><input type=checkbox id=box><input type=checkbox id=agree>\
         <div id=cover class=modal style='position:fixed;left:0;top:0;width:60px;height:40px'></div>\
         <p style=margin-top:200px><button id=menu onmouseenter=\"tip.hidden = false\">menu</button></p>\
         <div id=tip hidden style='position:fixed;inset:0'></div>",
    );
    let failure = |words: &[&str]| run(&session.context, words).unwrap_err();
    let check = || run(&session.context, &["check", "#agree"]).unwrap().json["changed"].clone();
    assert_eq!((check(), check()), (json!(true), json!(false)));
    assert_eq!(
        session.eval("document.querySelector('#agree').checked"),
        true
    );
    assert_eq!(failure(&["check", "#under"]).code, Code::NotEditable);
    let covered = failure(&["click", "#under"]);
    assert_eq!(covered.code, Code::Covered);
    assert_eq!(
        covered.message,
        r#"#under is covered by <div id="cover" class="modal">"#
    );
    assert_eq!(failure(&["click", "#off"]).code, Code::Disabled);
    assert_eq!(failure(&["hover", "#gone"]).code, Code::Hidden);
    assert_eq!(failure(&["fill", "#box", "x"]).code, Code::NotEditable);
    let hovered = failure(&["click", "#menu"]).message;
    assert_eq!(
        hovered, r#"#menu is covered by <div id="tip">"#,
        "what the hover opened stops the press"
    );
    assert_eq!(
        session.eval("document.querySelector('#under').textContent"),
        "under"
    );
}

#[test]
fn selects_choose_options_and_uploads_skip_the_picker() {
    let page = "<select id=size><option value=s>Small<option value=l>Large</select><input type=file id=file>";
    let session = Session::allowing(&[Capability::Files], &data_url(&format!("{LOG}{page}")));
    let chosen = run(&session.context, &["select", "#size", "Large"]).unwrap();
    assert_eq!(chosen.json["chosen"], json!(["Large"]));
    assert_eq!(session.eval("document.querySelector('#size').value"), "l");
    let change = events(&session, "change");
    assert_eq!(
        change[0]["trusted"], true,
        "the arrow keys fire a trusted change"
    );

    let file = std::env::temp_dir().join(format!("stophium-upload-{}.txt", std::process::id()));
    std::fs::write(&file, "hello").unwrap();
    let path = file.to_str().unwrap();
    run(&session.context, &["upload", "#file", path]).unwrap();
    assert_eq!(
        session.eval("document.querySelector('#file').files[0].size"),
        5
    );
    std::fs::remove_file(&file).ok();
    let missing = run(&session.context, &["upload", "#file", "/nonexistent"]).unwrap_err();
    assert_eq!(missing.code, Code::Io);
}

#[test]
fn find_acts_on_what_a_person_would_name() {
    let session = Session::open(
        "<label>Email <input id=email></label><input id=search placeholder='Search docs'>\
         <button onclick=\"this.textContent = 'sent'\">Send it</button><p>Read <a href=/more onclick='event.preventDefault(); this.id = \"opened\"'>more</a></p>",
    );
    let find = |words: &[&str]| run(&session.context, &[&["find"], words].concat());
    find(&["label", "email", "fill", "a@b.c"]).unwrap();
    find(&["placeholder", "search", "type", "rust"]).unwrap();
    let sent = find(&["role", "button", "click", "--name", "send"]).unwrap();
    assert!(
        sent.json["ref"].as_str().unwrap().starts_with('@'),
        "{}",
        sent.json
    );
    assert_eq!(sent.json["matches"], 1);
    let target = sent.json["target"].as_str().unwrap();
    assert!(target.ends_with(r#" button "Send it""#), "{target}");
    let done = sent.text.lines().next().unwrap();
    assert_eq!(done, format!("ok {}", target.replace('"', "")));
    let fields = "[...document.querySelectorAll('input, button')].map((field) => field.value || field.textContent)";
    assert_eq!(session.eval(fields), json!(["a@b.c", "rust", "sent"]));
    find(&["text", "more", "click"]).unwrap();
    assert_eq!(session.eval("document.querySelector('a').id"), "opened");
    let none = find(&["role", "button", "click", "--name", "cancel"]).unwrap_err();
    assert_eq!(none.code, Code::NotFound);
    let first = find(&["role", "textbox", "focus"]).unwrap().text;
    assert!(first.starts_with("ok (first of 2 matches) @"), "{first}");
}

#[test]
fn held_keys_stay_down_between_commands_and_go_with_later_clicks() {
    let session = Session::open(&format!(
        "{LOG}<button id=b onclick=\"this.textContent = event.shiftKey\">b</button>"
    ));
    let cli = |words: &[&str]| run(&session.context, words).unwrap().text;
    assert!(cli(&["keydown", "Shift"]).starts_with("ok\n"));
    cli(&["click", "#b"]);
    assert_eq!(cli(&["get", "text", "#b"]), "true");
    let ups = || events(&session, "keyup").len();
    assert_eq!(
        (events(&session, "keydown")[0]["key"].clone(), ups()),
        (json!("Shift"), 0)
    );
    cli(&["keyup", "Shift"]);
    cli(&["click", "#b"]);
    assert_eq!(
        (cli(&["get", "text", "#b"]), ups()),
        ("false".to_owned(), 1)
    );
}
