use std::rc::Rc;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::matches;
use crate::allow;
use crate::batch::Line;
use crate::cdp::Connection;
use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::held::Held;
use crate::tab;
use crate::testing::{self, Session};

/// The shop page fetches a missing address as it loads. Its button fetches items, and its
/// link fetches more items once the click is long over.
fn shop(path: &str, _: u16) -> String {
    match path {
        "/api/items" => r#"{"items":[1,2]}"#.to_owned(),
        "/api/later" => "[]".to_owned(),
        "/api/missing" => String::new(),
        _ => "<p id=out>none</p>\
              <button onclick=\"fetch('/api/items').then(r => r.json()).then(j => out.textContent = j.items)\">load</button>\
              <a href=#later onclick=\"setTimeout(() => fetch('/api/later'), 700)\">later</a>\
              <script>fetch('/api/missing')</script>"
            .to_owned(),
    }
}

/// Runs `argv` as the command line would, on `held` when given.
fn run(session: &Session, held: Option<&Rc<Held>>, argv: &[&str]) -> Result<Output> {
    let argv: Vec<String> = argv.iter().map(|word| (*word).to_owned()).collect();
    let line = Line::parse(&argv)?;
    let context = Context {
        store: session.context.store.clone(),
        session: session.context.session.clone(),
        within: None,
        tab: None,
        held: held.map(Rc::clone),
        capture: line.capture,
        budget: Rc::default(),
    };
    allow::run(line.command, &context)
}

fn urls(listed: &Value) -> Vec<String> {
    let entries = listed.as_array().unwrap().iter();
    let path = |entry: &Value| {
        entry["url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned()
    };
    entries.map(path).collect()
}

#[test]
fn patterns_match_any_run_of_characters() {
    assert!(matches("*/api/*", "http://127.0.0.1:8000/api/items"));
    assert!(matches(
        "**/api/**",
        "https://shop.example/v2/api/items?page=2"
    ));
    assert!(!matches("*/api/*", "https://shop.example/apis/items"));
}

#[test]
fn captured_requests_keep_their_bodies_and_failures_are_errors() {
    let session = Session::new();
    let url = format!("http://127.0.0.1:{}/", testing::serve(shop));
    run(&session, None, &["open", &url, "--capture", "*/api/*"]).unwrap();
    let clicked = run(&session, None, &["click", "button", "--capture", "*/api/*"]).unwrap();
    assert_eq!(clicked.json["action"], "clicked");

    let requests = run(&session, None, &["network", "requests"]).unwrap();
    assert_eq!(
        urls(&requests.json),
        ["missing", "items"],
        "{}",
        requests.text
    );
    assert_eq!(requests.json[0]["status"], 404);
    assert_eq!(requests.json[1]["type"], "Fetch");
    assert!(requests.json[1].get("body").is_none());
    let responses = ["network", "responses", "--match", "*/items", "--body"];
    let responses = run(&session, None, &responses).unwrap();
    assert_eq!(responses.json[0]["body"], json!({"items": [1, 2]}));
    assert!(
        responses.text.contains(r#"{"items":[1,2]}"#),
        "{}",
        responses.text
    );

    run(&session, None, &["wait", "10"]).unwrap();
    let errors = run(&session, None, &["errors"]).unwrap();
    assert_eq!(errors.json.as_array().unwrap().len(), 1, "{}", errors.text);
    assert_eq!(errors.json[0]["text"], "GET 404");
    assert!(
        errors.json[0]["url"]
            .as_str()
            .unwrap()
            .ends_with("/api/missing")
    );
    let console = run(&session, None, &["console"]).unwrap();
    let missing = console.text.matches("status of 404").count();
    assert_eq!(
        missing, 1,
        "once, though later commands repeat the log: {}",
        console.text
    );

    run(&session, None, &["network", "requests", "--clear"]).unwrap();
    let cleared = run(&session, None, &["network", "requests"]).unwrap();
    assert_eq!(cleared.json, json!([]));
}

#[test]
fn a_held_connection_records_between_commands() {
    let session = Session::new();
    let held = Rc::new(Held::default());
    let url = format!("http://127.0.0.1:{}/", testing::serve(shop));
    run(
        &session,
        Some(&held),
        &["open", &url, "--capture", "*/api/*"],
    )
    .unwrap();
    run(&session, Some(&held), &["click", "a"]).unwrap();
    thread::sleep(Duration::from_millis(1500));
    let requests = run(&session, Some(&held), &["network", "requests"]).unwrap();
    assert_eq!(
        urls(&requests.json),
        ["missing", "later"],
        "{}",
        requests.text
    );
}

/// The two common tells of a DevTools client: a getter on an error's stack, and
/// `Error.prepareStackTrace`, which only run when a client reads what the page logs.
const PROBE: &str = "<p id=hits>0</p><button onclick=probe()>probe</button><script>
let hits = 0;
const hit = () => { hits += 1; document.getElementById('hits').textContent = hits; };
Object.defineProperty(Error, 'prepareStackTrace', {configurable: true, get() { hit(); }, set() {}});
function probe() {
  const trap = new Error('trap');
  Object.defineProperty(trap, 'stack', {get() { hit(); return ''; }});
  console.debug(trap);
  console.debug(new Error('plain'));
}
probe();
</script>";

#[test]
fn the_page_cannot_tell_it_is_recorded() {
    let session = Session::new();
    let page = testing::data_url(PROBE);
    run(&session, None, &["open", &page, "--capture", "*"]).unwrap();
    run(&session, None, &["click", "button", "--capture", "*"]).unwrap();
    let held = Rc::new(Held::default());
    run(
        &session,
        Some(&held),
        &["click", "button", "--capture", "*"],
    )
    .unwrap();
    let hits = run(&session, None, &["get", "text", "#hits"]).unwrap();
    assert_eq!(hits.text, "0");

    let record = session.context.store.load("test").unwrap().unwrap();
    let mut client = Connection::open(&record.ws_url).unwrap();
    let first = tab::list(&mut client).unwrap().remove(0);
    let attached = client.attach(&first.id).unwrap();
    client
        .call("Runtime.enable", json!({}), Some(&attached))
        .unwrap();
    run(&session, None, &["click", "button"]).unwrap();
    let seen = run(&session, None, &["get", "text", "#hits"]).unwrap();
    assert_ne!(
        seen.text, "0",
        "Runtime.enable trips the probe, so the probe works"
    );
}
