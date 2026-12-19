use std::fs;
use std::path::Path;

use super::{Options, arguments, can_block, endpoint_from, fresh_profile, launch_detached};
use crate::browser::identity::Identity;
use crate::net::proxy::Upstream;

#[test]
fn stopping_a_detached_group_reaps_its_leader_and_helper() {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    use rustix::io::Errno;

    let mut leader = Command::new("cat")
        .stdin(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let group = i32::try_from(leader.id()).unwrap();
    let helper = Command::new("sleep")
        .arg("30")
        .process_group(group)
        .spawn()
        .unwrap();
    drop(leader.stdin.take());
    super::Started::of(group).stop();
    for mut child in [leader, helper] {
        assert_eq!(
            child.wait().unwrap_err().raw_os_error(),
            Some(Errno::CHILD.raw_os_error())
        );
    }
}

#[test]
fn endpoint_needs_a_port_and_a_browser_path() {
    let browser = endpoint_from("9222\n/devtools/browser/abc\n");
    assert_eq!(
        browser.as_deref(),
        Some("ws://127.0.0.1:9222/devtools/browser/abc")
    );
    for text in ["9222\n", "x\n/devtools/browser/abc", "9222\n/json/version"] {
        assert_eq!(endpoint_from(text), None, "{text}");
    }
}

#[test]
fn serve_adds_its_own_switches_around_the_identity_and_headed_drops_headless_and_its_window() {
    let options = Options {
        identity: Identity {
            seed: Some(7),
            ..Identity::default()
        },
        proxy: Some(Upstream::parse("http://user:pass@127.0.0.1:8080").unwrap()),
        block: Some("/c/engines/ab.dat".into()),
        ..Options::default()
    };
    let args = arguments(&options, Path::new("/tmp/profile"), None, None);
    for expected in [
        "--remote-debugging-port=0",
        "--user-data-dir=/tmp/profile",
        "--headless",
        "--window-size=1920,1032",
        "--proxy-server=http://127.0.0.1:8080",
        "--stophium-block=/c/engines/ab.dat",
        "--stophium-seed=7",
    ] {
        assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
    }
    assert_eq!(args.last().map(String::as_str), Some("about:blank"));
    let headed = Options {
        headed: true,
        ..options
    };
    let shown = arguments(&headed, Path::new("/tmp/profile"), None, None);
    let windowless = |arg: &String| arg == "--headless" || arg.starts_with("--window-size");
    assert!(!shown.iter().any(windowless));
}

#[test]
fn only_a_browser_with_the_block_library_can_block() {
    let dir = std::env::temp_dir().join(format!("stophium-can-block-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let chrome = dir.join("chrome");
    fs::write(&chrome, "").unwrap();
    let refused = can_block(&chrome).unwrap_err();
    assert!(refused.contains("libstophium_block"), "{refused}");
    fs::write(dir.join("libstophium_block.so"), "").unwrap();
    assert_eq!(can_block(&chrome), Ok(()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_fresh_profile_is_private_to_its_user() {
    use std::os::unix::fs::PermissionsExt;

    let profile = fresh_profile().unwrap();
    let mode = fs::metadata(&profile).unwrap().permissions().mode();
    fs::remove_dir(&profile).unwrap();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn a_detached_browser_that_exits_early_reports_its_last_stderr_lines() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("stophium-stderr-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let chrome = dir.join("chrome");
    let script = "#!/bin/sh\necho starting >&2\necho 'No usable sandbox!' >&2\nexit 1\n";
    fs::write(&chrome, script).unwrap();
    fs::set_permissions(&chrome, fs::Permissions::from_mode(0o755)).unwrap();
    let options = Options {
        identity: Identity {
            chrome: Some(chrome),
            ..Identity::default()
        },
        user_data_dir: Some(dir.join("profile")),
        ..Options::default()
    };
    fs::create_dir_all(dir.join("profile")).unwrap();
    let error = launch_detached(&options).unwrap_err();
    assert!(
        error.starts_with("chromium exited before it was ready"),
        "{error}"
    );
    assert!(
        error.ends_with("chromium stderr:\nstarting\nNo usable sandbox!"),
        "{error}"
    );
    fs::remove_dir_all(dir).unwrap();
}
