use std::rc::Rc;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::recorder::cut;
use super::{Entry, append, read, summary};
use crate::browser::tab;
use crate::cdp::Connection;
use crate::cli::allow::Capability;
use crate::cli::commands::{Context, Output};
use crate::cli::held::Held;
use crate::cli::testing::{self, Session};
use crate::failure::{Code, Result};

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
    let held = held.map(Rc::clone);
    testing::run(
        &Context {
            held,
            ..session.command()
        },
        argv,
    )
}

/// The last part of each listed address.
fn urls(listed: &Value) -> Vec<&str> {
    let entries = listed.as_array().unwrap();
    let urls = entries.iter().filter_map(|entry| entry["url"].as_str());
    urls.filter_map(|url| url.rsplit('/').next()).collect()
}

#[test]
fn files_keep_whole_entries_and_bodies_are_cut() {
    let seed = crate::browser::identity::random_seed();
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
}

#[test]
fn a_response_line_says_when_its_body_is_base64_or_cut() {
    let entry = json!({"method": "GET", "status": 200, "type": "Image", "url": "https://x/a.png",
        "size": 9.0, "base64": true, "truncated": true});
    let entry: Entry = serde_json::from_value(entry).unwrap();
    let line = "GET 200 Image https://x/a.png 9 bytes base64 truncated";
    assert_eq!(summary(&entry), line);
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
    let first = tab::list(&mut client, None).unwrap().remove(0);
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

/// What a page can read about a fetch of `/api/data`: its status, type, headers and body, and
/// its resource timing entry, timing aside.
const PROBE_FETCH: &str = "fetch('/api/data?' + Math.random(), {cache: 'no-store'}).then(r =>
  r.text().then(body => {
    const entry = performance.getEntriesByType('resource').at(-1);
    return [r.status, r.type, [...r.headers].join(), body, entry.nextHopProtocol,
      entry.encodedBodySize, entry.decodedBodySize, entry.transferSize > 0, entry.responseStatus,
      entry.deliveryType, entry.initiatorType, entry.renderBlockingStatus];
  }), failed => 'failed: ' + failed.message)";

/// What `fetch` of `path` gives the page: status, type, the `x-from` header and the body.
fn fetched(session: &Session, path: &str) -> Value {
    let script = format!(
        "fetch('{path}').then(r => r.text().then(body => [r.status, r.headers.get('content-type'),
           r.headers.get('x-from'), body]), failed => 'failed')"
    );
    run(session, None, &["eval", &script]).unwrap().json["value"].clone()
}

#[test]
fn routes_answer_or_fail_requests_while_commands_run_and_the_page_cannot_tell() {
    let denied = run(
        &Session::open(""),
        None,
        &["network", "route", "*", "--abort"],
    );
    assert_eq!(denied.unwrap_err().code, Code::Denied);
    let url = format!("http://127.0.0.1:{}/", testing::site());
    let session = Session::allowing(&[Capability::Eval, Capability::Route], &url);
    let cli = |argv: &[&str]| run(&session, None, argv).unwrap();
    let real = json!([200, "application/json", null, r#"{"real":true}"#]);
    let unseen = cli(&["eval", PROBE_FETCH]).json["value"].clone();

    cli(&["network", "route", "*/api/*", "--body", r#"{"mock":1}"#]);
    let mocked = json!([200, "application/json", null, r#"{"mock":1}"#]);
    assert_eq!(fetched(&session, "/api/data"), mocked);
    let routed = [
        "network", "route", "*/api/*", "--status", "404", "--body", "gone",
    ];
    cli(&[&routed[..], &["--header", "x-from:stophium"]].concat());
    assert_eq!(
        fetched(&session, "/api/data"),
        json!([404, null, "stophium", "gone"])
    );
    cli(&["network", "route", "*/api/*", "--abort"]);
    assert_eq!(fetched(&session, "/api/data"), "failed");
    let between = "fetch('/api/data').then(r => r.status, () => 'failed')";
    assert_eq!(
        session.eval(between),
        200,
        "not intercepted between commands"
    );

    cli(&[
        "network",
        "route",
        "*/api/*",
        "--abort",
        "--resource-type",
        "image,script",
    ]);
    assert_eq!(fetched(&session, "/api/data"), real);
    let passed = cli(&["eval", PROBE_FETCH]).json["value"].clone();
    assert_eq!(
        passed, unseen,
        "a request paused and let go looks untouched"
    );
    assert_eq!(cli(&["network", "unroute"]).json["removed"], 1);
    let record = session.context.store.load("test").unwrap().unwrap();
    assert!(record.carried.overrides.is_empty(), "no routes, no Fetch");
}

#[test]
fn credentials_answer_the_login_prompts_of_their_own_site_only() {
    let port = testing::site();
    let url = format!("http://127.0.0.1:{port}/");
    let session = Session::allowing(&[Capability::Eval], &url);
    let cli = |argv: &[&str]| run(&session, None, argv).unwrap();
    let set = cli(&["set", "credentials", "u", "p"]);
    assert_eq!(
        set.text,
        format!("credentials of u for http://127.0.0.1:{port}, while commands run")
    );
    assert_eq!(
        fetched(&session, "/auth"),
        json!([200, "text/plain", null, "in"])
    );
    cli(&["open", &format!("http://localhost:{port}/")]);
    assert_eq!(
        fetched(&session, "/auth")[0],
        401,
        "another site's prompt is cancelled"
    );
}
