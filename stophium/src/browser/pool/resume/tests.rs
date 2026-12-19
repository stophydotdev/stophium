use std::time::Duration;

use crate::browser::pool::{Pool, Settings};
use crate::browser::{Context, Parked};
use crate::cli::testing;
use crate::failure::Code;

const SECONDS: Duration = Duration::from_secs(20);

/// Shows the cookie and localStorage it found in its title, then sets both.
fn pages(_: &str, _: u16) -> String {
    "<title></title><script>document.title = (document.cookie || 'none') + ' ' + \
     (localStorage.getItem('k') || 'none'); document.cookie = 'sid=1'; \
     localStorage.setItem('k', 'v')</script>"
        .to_owned()
}

fn title(html: &str) -> &str {
    html.split("<title>")
        .nth(1)
        .and_then(|rest| rest.split("</title>").next())
        .unwrap_or_default()
}

#[test]
fn a_session_parked_on_one_pool_wakes_from_its_bytes_on_another() {
    let page = format!("http://127.0.0.1:{}/app", testing::serve(pages));
    let settings = || Settings {
        browsers: 1,
        reserve: 0,
        ..Settings::default()
    };
    let a = Pool::new(settings());
    let fresh = Parked::new(Context::default());
    assert_eq!(
        a.resume(&fresh, None, SECONDS)
            .err()
            .map(|failure| failure.code),
        Some(Code::Usage)
    );
    let (first, parked) = a.resume(&fresh, Some(&page), SECONDS).unwrap();
    assert_eq!(title(&first.html), "none none");
    let bytes = parked.to_bytes();
    drop(a);

    let b = Pool::new(settings());
    let arrived = Parked::from_bytes(&bytes).unwrap();
    assert_eq!(arrived.url.as_deref(), Some(page.as_str()));
    let (second, again) = b.resume(&arrived, None, SECONDS).unwrap();
    assert_eq!(title(&second.html), "sid=1 v");
    assert_eq!(again.state.cookies[0].name, "sid");
    assert!(Parked::from_bytes(b"not a session").is_err());
}
