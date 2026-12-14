use std::io::{BufRead, BufReader, Write};
use std::thread;
use std::time::{Duration, Instant};

use super::{Arrival, Move, close, close_tab, get, new_tab, open, screenshot, tabs, travel};
use crate::failure::Code;
use crate::testing::{Session, listen, options};
use crate::wait::Load;

#[test]
fn a_session_outlives_each_command_until_it_is_closed() {
    let session = Session::new();
    let context = &session.context;
    let one = "data:text/html,<title>one</title>";
    let two = "data:text/html,<title>two</title><p style='height:3000px'>tall</p>";

    let first = open(context, one, &options(), Arrival::LOADED).unwrap();
    assert_eq!(first.json["started"], true);
    let again = open(context, two, &options(), Arrival::LOADED).unwrap();
    assert_eq!(again.json["started"], false);
    assert_eq!(again.json["tab"], first.json["tab"]);
    let back = travel(context, Move::Back, Duration::ZERO).unwrap();
    assert_eq!(back.json["title"], "one");
    let forward = travel(context, Move::Forward, Duration::ZERO).unwrap();
    assert_eq!(forward.json["title"], "two");
    assert_eq!(get(context, true).unwrap().text, "two");

    let shot = session.dir.join("full.png");
    screenshot(context, &shot, true).unwrap();
    let png = std::fs::read(&shot).unwrap();
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert!(height >= 3000, "full page is {height}px tall");

    let added = new_tab(context, Some(one), false).unwrap().json;
    let listed = tabs(context).unwrap().json;
    let listed = listed.as_array().unwrap();
    let selected = listed.iter().find(|tab| tab["selected"] == true).unwrap();
    assert_eq!((listed.len(), &selected["tab"]), (2, &added["tab"]));
    close_tab(context).unwrap();
    assert_eq!(get(context, true).unwrap().text, "two");
    let (_, mut connection, before) = super::current(context).unwrap();
    let window = new_tab(context, Some(one), true).unwrap().json;
    let (_, _, opened) = super::current(context).unwrap();
    let windows = [before, opened].map(|tab| {
        let target = serde_json::json!({"targetId": tab.id});
        connection
            .call("Browser.getWindowForTarget", target, None)
            .unwrap()["windowId"]
            .clone()
    });
    assert_ne!(windows[0], windows[1], "a window of its own");
    assert_eq!(window["title"], "one");
    close_tab(context).unwrap();

    let profile = context.store.load("test").unwrap().unwrap().profile;
    assert_eq!(close(context).unwrap().json["closed"], true);
    assert!(!profile.exists(), "the session's own profile is removed");
    assert_eq!(get(context, false).unwrap_err().code, Code::NoSession);
}

#[test]
fn domcontentloaded_returns_before_a_stalled_image_and_load_waits_for_it() {
    const STALL: Duration = Duration::from_secs(3);
    let port = listen(|stream| {
        let mut request = String::new();
        BufReader::new(&stream).read_line(&mut request).ok();
        let path = request.split(' ').nth(1).unwrap_or("/");
        if path.starts_with("/stall") {
            thread::sleep(STALL);
        }
        let body = format!("<title>text</title><p>ready</p><img src='/stall{path}'>");
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
        write!(
            &stream,
            "{head}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .ok();
    })
    .port();
    let session = Session::new();
    open(&session.context, "about:blank", &options(), Arrival::LOADED).unwrap();
    let early = Arrival {
        until: Load::Domcontentloaded,
        challenge: Duration::ZERO,
    };
    let started = Instant::now();
    let url = format!("http://127.0.0.1:{port}/early");
    let opened = open(&session.context, &url, &options(), early).unwrap();
    assert!(started.elapsed() < STALL, "took {:?}", started.elapsed());
    assert_eq!(opened.json["title"], "text");

    let waited = Instant::now();
    let loaded = format!("http://127.0.0.1:{port}/loaded");
    open(&session.context, &loaded, &options(), Arrival::LOADED).unwrap();
    assert!(waited.elapsed() >= STALL, "took {:?}", waited.elapsed());
}
