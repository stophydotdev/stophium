use std::path::Path;

use super::{Options, arguments, endpoint_from};
use crate::identity::Identity;
use crate::proxy::Upstream;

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
        ..Options::default()
    };
    let args = arguments(&options, Path::new("/tmp/profile"), None);
    for expected in [
        "--remote-debugging-port=0",
        "--user-data-dir=/tmp/profile",
        "--headless",
        "--window-size=1920,1032",
        "--proxy-server=http://127.0.0.1:8080",
        "--stophium-seed=7",
    ] {
        assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
    }
    assert_eq!(args.last().map(String::as_str), Some("about:blank"));
    let headed = Options {
        headed: true,
        ..options
    };
    let shown = arguments(&headed, Path::new("/tmp/profile"), None);
    let windowless = |arg: &String| arg == "--headless" || arg.starts_with("--window-size");
    assert!(!shown.iter().any(windowless));
}
