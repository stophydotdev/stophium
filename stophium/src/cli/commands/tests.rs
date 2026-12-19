use std::time::Duration;

use super::{Move, close, close_tab, get, new_tab, open, screenshot, tabs, travel};
use crate::cli::testing::{Session, options};
use crate::failure::Code;

#[test]
fn a_session_outlives_each_command_until_it_is_closed() {
    let session = Session::new();
    let context = &session.context;
    let one = "data:text/html,<title>one</title>";
    let two = "data:text/html,<title>two</title><p style='height:3000px'>tall</p>";

    let first = open(context, one, &options(), Duration::ZERO).unwrap();
    assert_eq!(first.json["started"], true);
    let again = open(context, two, &options(), Duration::ZERO).unwrap();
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
