use std::rc::Rc;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::recorder::cut;
use super::{append, matches, read};
use crate::allow;
use crate::batch::Line;
use crate::cdp::Connection;
use crate::commands::Output;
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
    let (line, mut context) = (Line::parse(&argv)?, session.command());
    (context.held, context.capture) = (held.map(Rc::clone), line.capture);
    allow::run(line.command, &context)
}

/// The last part of each listed address.
fn urls(listed: &Value) -> Vec<&str> {
    let entries = listed.as_array().unwrap();
    let urls = entries.iter().filter_map(|entry| entry["url"].as_str());
    urls.filter_map(|url| url.rsplit('/').next()).collect()
}

#[test]
fn files_keep_whole_entries_bodies_are_cut_and_patterns_match_any_run() {
    let seed = crate::identity::random_seed();
    let dir = std::env::temp_dir().join(format!("stophium-files-{seed:016x}"));
    let path = dir.join("console.jsonl");
    append(&path, &json!({"text": "one"})).unwrap();
    append(&path, &json!({"text": "two"})).unwrap();
    std::fs::write(dir.join("console.old.jsonl"), "{\"half\n").unwrap();
    let entries = read(&path, |_| true).unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| &entry["text"])
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
    std::fs::remove_dir_all(dir).unwrap();

    assert_eq!(cut("short"), ("short", false));
    let long = format!("a{}", "é".repeat(5 << 19));
    let (kept, truncated) = cut(&long);
    assert!(truncated && kept.len() == (5 << 20) - 1, "{}", kept.len());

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
    let cli = |argv: &[&str]| run(&session, None, argv).unwrap();
    let url = format!("http://127.0.0.1:{}/", testing::serve(shop));
    cli(&["open", &url, "--capture", "*/api/*"]);
    let clicked = cli(&["click", "button", "--capture", "*/api/*"]);
    assert_eq!(clicked.json["action"], "clicked");

    let listed = cli(&["network", "requests"]);
    assert_eq!(urls(&listed.json), ["missing", "items"], "{}", listed.text);
    let (missing, items) = (&listed.json[0], &listed.json[1]);
    assert!(missing["status"] == 404 && items["type"] == "Fetch" && items.get("body").is_none());
    let responses = cli(&["network", "responses", "--match", "*/items", "--body"]);
    assert_eq!(responses.json[0]["body"], json!({"items": [1, 2]}));
    assert!(
        responses.text.contains(r#"{"items":[1,2]}"#),
        "{}",
        responses.text
    );

    cli(&["wait", "10"]);
    let errors = cli(&["errors"]);
    assert_eq!(errors.json.as_array().unwrap().len(), 1, "{}", errors.text);
    let failed = errors.json[0]["url"].as_str().unwrap();
    assert!(errors.json[0]["text"] == "GET 404" && failed.ends_with("/api/missing"));
    let console = cli(&["console"]).text;
    let once = console.matches("status of 404").count() == 1;
    assert!(
        once,
        "once, though later commands repeat the log: {console}"
    );

    cli(&["network", "requests", "--clear"]);
    assert_eq!(cli(&["network", "requests"]).json, json!([]));
}

#[test]
fn a_held_connection_records_between_commands() {
    let session = Session::new();
    let held = Rc::new(Held::default());
    let cli = |argv: &[&str]| run(&session, Some(&held), argv).unwrap();
    let url = format!("http://127.0.0.1:{}/", testing::serve(shop));
    cli(&["open", &url, "--capture", "*/api/*"]);
    cli(&["click", "a"]);
    thread::sleep(Duration::from_millis(1500));
    let listed = cli(&["network", "requests"]);
    assert_eq!(urls(&listed.json), ["missing", "later"], "{}", listed.text);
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
    let held = Rc::new(Held::default());
    let cli = |kept, argv: &[&str]| run(&session, kept, argv).unwrap();
    cli(None, &["open", &testing::data_url(PROBE), "--capture", "*"]);
    cli(None, &["click", "button", "--capture", "*"]);
    cli(Some(&held), &["click", "button", "--capture", "*"]);
    assert_eq!(cli(None, &["get", "text", "#hits"]).text, "0");

    let record = session.context.store.load("test").unwrap().unwrap();
    let mut client = Connection::open(&record.ws_url).unwrap();
    let first = tab::list(&mut client).unwrap().remove(0);
    let attached = client.attach(&first.id).unwrap();
    client
        .call("Runtime.enable", json!({}), Some(&attached))
        .unwrap();
    cli(None, &["click", "button"]);
    let seen = cli(None, &["get", "text", "#hits"]).text;
    assert_ne!(
        seen, "0",
        "Runtime.enable trips the probe, so the probe works"
    );
}
