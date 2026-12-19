use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cli::testing;
use crate::{Admission, Browser, Context, Launch};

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

    let mut far = browser.session(Context::default(), Duration::ZERO);
    let too_far = far.read(&page, Duration::MAX).err().unwrap();
    assert_eq!(too_far.code, crate::failure::Code::Usage, "{too_far}");
    assert!(far.wake(Duration::MAX).is_err() && far.parked());
    let context = browser.context(Context::default()).unwrap();
    assert!(context.read(&page, Duration::MAX).is_err());
    drop(context);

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

#[test]
fn a_session_waits_for_an_admission_slot_and_opens_nothing_without_one() {
    let page = format!("http://127.0.0.1:{}/app", testing::serve(pages));
    let browser = Browser::launch(&Launch::default()).unwrap();
    let before = contexts(&browser);
    let admission = Admission::with_slots(1, 0, 0);
    let _taken = admission
        .enter(Instant::now() + Duration::from_secs(1))
        .unwrap();
    let mut session = browser
        .session(Context::default(), Duration::from_secs(600))
        .admitted_by(&admission);
    let refused = session
        .read(&page, Duration::from_millis(300))
        .err()
        .unwrap();
    assert!(refused.to_string().contains("no CPU slot"), "{refused}");
    assert_eq!(contexts(&browser), before);
}

#[test]
fn a_session_does_not_wake_without_room_in_memory() {
    let page = format!("http://127.0.0.1:{}/app", testing::serve(pages));
    let browser = Browser::launch(&Launch::default()).unwrap();
    let before = contexts(&browser);
    let full = Admission::with_slots(3, 0, u64::MAX);
    let mut session = browser
        .session(Context::default(), Duration::from_secs(600))
        .admitted_by(&full);
    let refused = session
        .read(&page, Duration::from_millis(300))
        .err()
        .unwrap();
    assert!(refused.to_string().contains("no memory"), "{refused}");
    assert!(session.wake(Duration::from_millis(300)).is_err());
    assert_eq!(contexts(&browser), before);
}
