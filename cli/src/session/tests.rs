use std::cell::Cell;

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::json;

use super::{Record, Store};
use crate::failure::Code;

thread_local! {
    /// Makes a record unable to tell on this thread whether its process runs on its profile,
    /// as on a platform without `/proc`.
    pub(super) static NO_PROC: Cell<bool> = const { Cell::new(false) };
}

fn store() -> (Store, std::path::PathBuf) {
    let seed = crate::identity::random_seed();
    let dir = std::env::temp_dir().join(format!("stophium-store-{seed:016x}"));
    (Store::at(dir.clone()), dir)
}

#[test]
fn records_round_trip_list_by_name_and_are_cleared_once_their_browser_is_gone() {
    let (store, dir) = store();
    let ws_url = "ws://127.0.0.1:1/devtools/browser/x".to_owned();
    let tab = Some("ABC".to_owned());
    let record = Record {
        pid: 42,
        ws_url,
        tab,
        ..Record::default()
    };
    assert_eq!(store.load("shop").unwrap(), None);
    store.save("shop", &record).unwrap();
    store.save("a-1", &record).unwrap();
    assert_eq!(store.load("shop").unwrap(), Some(record));
    assert_eq!(store.names().unwrap(), ["a-1", "shop"]);
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr();
    let stale = format!("ws://{}/devtools/browser/x", closed.unwrap());
    let old = Record {
        pid: i32::MAX,
        ws_url: stale,
        ..Record::default()
    };
    store.save("old", &old).unwrap();
    assert!(store.running("old").unwrap().is_none());
    assert_eq!(store.load("old").unwrap(), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn names_that_could_escape_the_folder_are_refused() {
    let (store, _) = store();
    for name in ["", "../x", "a/b", "a.json", &"x".repeat(65)] {
        assert_eq!(store.load(name).unwrap_err().code, Code::Usage, "{name}");
    }
}

#[test]
fn closing_keeps_cookies_set_just_before_it() {
    let (store, dir) = store();
    let user_data_dir = Some(dir.join("profile"));
    let options = crate::launch::Options {
        user_data_dir,
        ..crate::testing::options()
    };
    let cookie = json!({"cookies": [{
        "name": "kept", "value": "1", "domain": "example.com", "path": "/",
        "expires": 4_102_444_800_i64,
    }]});
    let (_, mut connection, _) = store.open("cookies", &options).unwrap();
    connection.call("Storage.setCookies", cookie, None).unwrap();
    assert!(store.close("cookies").unwrap());
    let (_, mut reopened, started) = store.open("cookies", &options).unwrap();
    assert!(started);
    let cookies = reopened
        .call("Storage.getCookies", json!({}), None)
        .unwrap();
    let names = cookies["cookies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["name"]);
    assert!(names.into_iter().any(|name| name == "kept"), "{cookies}");
    store.close("cookies").unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_paused_browser_keeps_its_record_and_profile_where_proc_cannot_tell_and_others_still_list() {
    let session = crate::testing::Session::open("<p>paused</p>");
    let store = &session.context.store;
    let answering = crate::testing::listen(|stream| {
        if let Ok(mut socket) = tungstenite::accept(stream) {
            socket.read().ok();
        }
    });
    let other = Record {
        pid: std::process::id().cast_signed(),
        ws_url: format!("ws://{answering}/devtools/browser/x"),
        ..Record::default()
    };
    store.save("other", &other).unwrap();
    let record = store.load("test").unwrap().unwrap();
    let group = Pid::from_raw(record.pid).unwrap();
    kill_process_group(group, Signal::STOP).unwrap();
    NO_PROC.set(true);
    let listed = crate::commands::sessions(store);
    NO_PROC.set(false);
    kill_process_group(group, Signal::CONT).unwrap();
    let listed = listed.unwrap();
    assert_eq!(listed.json, json!(["other", "test"]));
    assert!(
        listed.text.starts_with("other\ntest (not answering: "),
        "{}",
        listed.text
    );
    assert_eq!(store.load("test").unwrap(), Some(record.clone()));
    assert!(
        record.profile.is_dir(),
        "the profile of a running browser stays"
    );
    store.forget("other", &other).unwrap();
}
