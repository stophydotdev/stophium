use serde_json::json;

use super::{Closed, Record, Store};
use crate::failure::Code;

fn store() -> (Store, std::path::PathBuf) {
    let seed = crate::browser::identity::random_seed();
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
    let options = crate::browser::launch::Options {
        user_data_dir,
        ..crate::cli::testing::options()
    };
    let cookie = json!({"cookies": [{
        "name": "kept", "value": "1", "domain": "example.com", "path": "/",
        "expires": 4_102_444_800_i64,
    }]});
    let (_, mut connection, _) = store.open("cookies", &options).unwrap();
    connection.call("Storage.setCookies", cookie, None).unwrap();
    assert_eq!(store.close("cookies").unwrap(), Some(Closed::Stopped));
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

#[cfg(target_os = "linux")]
#[test]
fn a_stale_session_never_signals_a_process_whose_start_time_differs() {
    let (store, dir) = store();
    let (mut sleeper, _) = sleeper_at_a_gone_address(&store, "reused", 1);
    assert_eq!(store.close("reused").unwrap(), Some(Closed::Stale));
    assert_eq!(store.load("reused").unwrap(), None);
    assert!(
        sleeper.try_wait().unwrap().is_none(),
        "the process at a reused pid still runs"
    );
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn session_folders_are_private_to_their_owner() {
    use std::os::unix::fs::PermissionsExt;

    let (store, dir) = store();
    store.save("private", &Record::default()).unwrap();
    let folder = store.folder("private").unwrap();
    for path in [&dir, &folder] {
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", path.display());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saving_an_unchanged_record_still_tightens_an_exposed_folder_and_file() {
    use std::fs::{Permissions, metadata, set_permissions};
    use std::os::unix::fs::PermissionsExt;

    let (store, dir) = store();
    store.save("exposed", &Record::default()).unwrap();
    let file = dir.join("exposed.json");
    set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();
    set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
    store.save("exposed", &Record::default()).unwrap();
    for (path, private) in [(&dir, 0o700), (&file, 0o600)] {
        let mode = metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, private, "{}", path.display());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "linux")]
fn sleeper_at_a_gone_address(
    store: &Store,
    name: &str,
    shift: u64,
) -> (std::process::Child, Record) {
    use std::os::unix::process::CommandExt;

    let sleeper = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = i32::try_from(sleeper.id()).unwrap();
    let started = crate::browser::launch::Started::of(pid);
    let gone = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let record = Record {
        pid,
        start_time: started.start_time.map(|time| time + shift),
        ws_url: format!("ws://{gone}/devtools/browser/x"),
        ..Record::default()
    };
    store.save(name, &record).unwrap();
    (sleeper, record)
}

#[cfg(target_os = "linux")]
#[test]
fn a_command_that_cannot_reach_the_browser_stops_it_before_forgetting_it() {
    let (store, dir) = store();
    let (mut sleeper, _) = sleeper_at_a_gone_address(&store, "hung", 0);
    assert!(store.running("hung").unwrap().is_none());
    assert_eq!(store.load("hung").unwrap(), None);
    assert!(
        !matches!(sleeper.try_wait(), Ok(None)),
        "the session's browser was left running without a record"
    );
    sleeper.kill().ok();
    sleeper.wait().ok();
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(target_os = "linux")]
#[test]
fn a_command_that_cannot_reach_the_browser_leaves_a_reused_pid_alone() {
    let (store, dir) = store();
    let (mut sleeper, _) = sleeper_at_a_gone_address(&store, "reused", 1);
    assert!(store.running("reused").unwrap().is_none());
    assert_eq!(store.load("reused").unwrap(), None);
    assert!(sleeper.try_wait().unwrap().is_none());
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
    std::fs::remove_dir_all(dir).ok();
}
