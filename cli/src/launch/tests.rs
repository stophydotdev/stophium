use std::path::Path;

use super::{Options, arguments, endpoint_from};
use crate::identity::Identity;
use crate::proxy::Upstream;

#[test]
fn endpoint_needs_a_port_and_a_browser_path() {
    assert_eq!(
        endpoint_from("9222\n/devtools/browser/abc\n").as_deref(),
        Some("ws://127.0.0.1:9222/devtools/browser/abc")
    );
    assert_eq!(endpoint_from("9222\n"), None);
    assert_eq!(endpoint_from("x\n/devtools/browser/abc"), None);
    assert_eq!(endpoint_from("9222\n/json/version"), None);
}

#[test]
fn serve_adds_its_own_switches_around_the_identity() {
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
}

#[test]
fn headed_drops_headless_and_its_window() {
    let options = Options {
        headed: true,
        ..Options::default()
    };
    let args = arguments(&options, Path::new("/tmp/profile"), None, None);
    assert!(!args.iter().any(|arg| arg == "--headless"));
    assert!(!args.iter().any(|arg| arg.starts_with("--window-size")));
}
