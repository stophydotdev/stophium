use std::time::Duration;

use crate::cli::testing;
use crate::fakes::{Origin, PASSWORD, Proxy, USER};
use crate::{Browser, Context, Launch};

const SECONDS: Duration = Duration::from_secs(20);

fn pages(path: &str, _: u16) -> String {
    match path {
        "/turnstile" => {
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/html\r\nConnection: close\r\n\
            Server: cloudflare\r\ncf-mitigated: challenge\r\n\r\n\
            <title>Just a moment...</title><div class=cf-turnstile></div>"
                .to_owned()
        }
        "/fills" => "<title>App</title><div id=app></div><script>fetch('/data')\
            .then(reply => reply.text()).then(text => { app.textContent = text; })</script>"
            .to_owned(),
        "/data" => {
            std::thread::sleep(Duration::from_millis(1500));
            "Filled in ".repeat(40)
        }
        "/small" => "<title>Small</title><p>ok</p>".to_owned(),
        "/clears" => "<title>Just a moment...</title><script>setTimeout(() => \
            { document.title = 'Shop'; }, 400)</script>"
            .to_owned(),
        "/passes" => "HTTP/1.1 403 Forbidden\r\nContent-Type: text/html\r\n\
            Connection: close\r\nServer: cloudflare\r\n\r\n<title>Just a moment...</title>\
            <div class=cf-turnstile></div><script>setTimeout(() => location.replace('/'), \
            300)</script>"
            .to_owned(),
        _ => "<p id=out></p><script>if (location.search) document.cookie = 'job=' + \
            location.search.slice(1); out.textContent = document.cookie || 'none'</script>"
            .to_owned(),
    }
}

#[test]
fn a_context_reads_through_its_own_logged_in_proxy_in_its_own_time_zone() {
    let origin = Origin::start();
    let upstream = Proxy::http(origin.address);
    let browser = Browser::launch(&Launch::default()).unwrap();
    let through = |password: &str| Context {
        proxy: Some(upstream.url(USER, password)),
        timezone: Some("Asia/Tokyo".to_owned()),
        ..Context::default()
    };
    let proxied = browser.context(through(PASSWORD)).unwrap();
    let page = proxied.read("http://shop.test/", SECONDS).unwrap();
    assert_eq!((page.status, page.url.as_str()), (200, "http://shop.test/"));
    assert!(page.html.contains("<title>Asia/Tokyo "), "{}", page.html);
    assert!(
        upstream
            .targets()
            .iter()
            .any(|target| target == "shop.test:80")
    );
    assert!(page.challenge.is_none());
    let bytes = proxied.bytes();
    let html = u64::try_from(page.html.len()).unwrap();
    assert!(bytes.sent > 0 && bytes.received > html, "{bytes:?}");

    let refused = browser.context(through("wrong")).unwrap();
    assert!(refused.read("http://shop.test/", SECONDS).is_err());
    let direct = browser.context(Context::default()).unwrap();
    assert!(direct.read("http://shop.test/", SECONDS).is_err());
    assert_eq!(direct.bytes().total(), 0);
}

#[test]
fn contexts_keep_their_own_cookies_and_report_challenges_instead_of_failing() {
    let site = format!("http://127.0.0.1:{}", testing::serve(pages));
    let browser = Browser::launch(&Launch::default()).unwrap();
    let [a, b] = [(); 2].map(|()| browser.context(Context::default()).unwrap());
    a.read(&format!("{site}/?a"), SECONDS).unwrap();
    let read = |context: &crate::BrowserContext<'_>| {
        let page = context.read(&format!("{site}/"), SECONDS).unwrap();
        page.html.contains("<p id=\"out\">job=a</p>")
    };
    assert_eq!([read(&a), read(&b)], [true, false]);
    let state = a.state().unwrap();
    let names: Vec<&str> = state
        .cookies
        .iter()
        .map(|cookie| cookie.name.as_str())
        .collect();
    assert_eq!(names, ["job"]);
    assert_eq!(b.state().unwrap().cookies, []);

    let waiting = browser
        .context(Context {
            challenge_wait: Some(Duration::from_millis(600)),
            ..Context::default()
        })
        .unwrap();
    let stayed = waiting.read(&format!("{site}/turnstile"), SECONDS).unwrap();
    let challenge = stayed.challenge.unwrap();
    assert_eq!(stayed.status, 403);
    assert_eq!(
        (challenge.vendor.as_str(), challenge.kind.as_str()),
        ("cloudflare", "turnstile")
    );
    assert!(!challenge.cleared && challenge.waited >= Duration::from_millis(600));
    let app = a.read(&format!("{site}/fills"), SECONDS).unwrap();
    assert!(app.html.contains("Filled in Filled in"), "{}", app.html);
    let started = std::time::Instant::now();
    let small = a.read(&format!("{site}/small"), SECONDS).unwrap();
    assert!(small.html.contains("<p>ok</p>"));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    let passed = a.read(&format!("{site}/passes"), SECONDS).unwrap();
    assert!(passed.challenge.is_some_and(|shown| shown.cleared));
    assert_eq!(
        passed.status, 200,
        "the status of the page past the challenge"
    );
    let cleared = a.read(&format!("{site}/clears"), SECONDS).unwrap();
    assert!(cleared.challenge.is_some_and(|shown| shown.cleared));
    assert!(
        cleared.html.contains("<title>Shop</title>"),
        "{}",
        cleared.html
    );
}
