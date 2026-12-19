use std::time::Duration;

use serde_json::{Value, json};

use crate::cli::testing;
use crate::{Browser, Context, Launch};

const SECONDS: Duration = Duration::from_secs(20);

/// Shows the cookie and localStorage it found in its title, then sets both.
fn pages(_: &str, _: u16) -> String {
    "<title></title><script>document.title = (document.cookie || 'none') + ' ' + \
     (localStorage.getItem('k') || 'none'); document.cookie = 'sid=1'; \
     localStorage.setItem('k', 'v')</script>"
        .to_owned()
}

fn contexts(browser: &Browser) -> usize {
    let mut connection = browser.connection.clone();
    let listed = connection.call("Target.getBrowserContexts", json!({}), None);
    listed.unwrap()["browserContextIds"]
        .as_array()
        .map_or(0, Vec::len)
}

fn title(html: &str) -> &str {
    html.split("<title>")
        .nth(1)
        .unwrap()
        .split("</title>")
        .next()
        .unwrap()
}

#[test]
fn a_parked_session_holds_no_context_and_wakes_with_its_cookies_storage_and_page() {
    let page = format!("http://127.0.0.1:{}/app", testing::serve(pages));
    let browser = Browser::launch(&Launch::default()).unwrap();
    let before = contexts(&browser);

    let mut busy = browser.session(Context::default(), Duration::from_secs(600));
    busy.read(&page, SECONDS).unwrap();
    assert!(!busy.park_if_idle().unwrap());

    let mut idle = browser.session(Context::default(), Duration::ZERO);
    assert_eq!(title(&idle.read(&page, SECONDS).unwrap().html), "none none");
    assert!(idle.park_if_idle().unwrap());
    assert_eq!(contexts(&browser), before + 1);
    assert_eq!(idle.saved().cookies[0].name, "sid");

    let woken = idle.wake(SECONDS).unwrap();
    let html = woken.state().unwrap();
    assert_eq!(html.origins[0].items[0].value, "v");
    assert_eq!(contexts(&browser), before + 2);
    let again = idle.read(&page, SECONDS).unwrap();
    assert_eq!(title(&again.html), "sid=1 v");
    assert_eq!(Value::from(idle.parked()), json!(false));
}
