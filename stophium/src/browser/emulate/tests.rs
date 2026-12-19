use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Emulation, accept_language};
use crate::cli::testing;
use crate::fakes::{Origin, PASSWORD, Proxy, USER};
use crate::{Browser, Context, Launch};

const SECONDS: Duration = Duration::from_secs(20);

/// What a frame or worker reports: its languages and time zone.
const READ: &str = "const read = () => [navigator.language, navigator.languages.join(','), \
    Intl.DateTimeFormat().resolvedOptions().timeZone];";

/// A page that reports what it, a cross-site iframe and a worker see, and every WebRTC
/// candidate it gathers, in its title. `/slow` holds its load event until they all reported.
fn pages(path: &str, port: u16) -> String {
    match path {
        "/slow" => {
            thread::sleep(Duration::from_millis(1500));
            String::new()
        }
        "/frame" => format!("<script>{READ} parent.postMessage(read(), '*')</script>"),
        _ => format!(
            "<title></title><script>{READ} const seen = {{main: read(), ice: []}};
            const show = () => document.title = JSON.stringify(seen);
            addEventListener('message', event => {{ seen.frame = event.data; show() }});
            const code = {READ:?} + ' postMessage(read())';
            const worker = new Worker(URL.createObjectURL(new Blob([code], {{type: 'text/javascript'}})));
            worker.onmessage = event => {{ seen.worker = event.data; show() }};
            const peer = new RTCPeerConnection(); peer.createDataChannel('probe');
            peer.onicecandidate = event => {{ if (event.candidate) seen.ice.push(event.candidate.candidate); show() }};
            peer.createOffer().then(offer => peer.setLocalDescription(offer)); show();
            </script><iframe src=http://localhost:{port}/frame></iframe><img src=/slow>"
        ),
    }
}

fn seen(html: &str) -> Value {
    let title = html
        .split("<title>")
        .nth(1)
        .unwrap()
        .split("</title>")
        .next()
        .unwrap();
    serde_json::from_str(title).unwrap()
}

#[test]
fn locale_becomes_accept_language_as_chromium_derives_it() {
    assert_eq!(accept_language("de-DE"), "de-DE,de");
    assert_eq!(accept_language("fr"), "fr");
    assert_eq!(Emulation::new(None, None), Emulation::default());
}

#[test]
fn contexts_of_one_browser_each_show_their_own_language_and_zone_in_every_frame_and_worker() {
    let site = format!("http://127.0.0.1:{}/", testing::serve(pages));
    let browser = Browser::launch(&Launch::default()).unwrap();
    for (locale, zone) in [("de-DE", "Europe/Berlin"), ("ja-JP", "Asia/Tokyo")] {
        let context = browser
            .context(Context {
                locale: Some(locale.to_owned()),
                timezone: Some(zone.to_owned()),
                ..Context::default()
            })
            .unwrap();
        let page = context.read(&site, SECONDS).unwrap();
        let language = locale.split('-').next().unwrap();
        let expected = json!([locale, format!("{locale},{language}"), zone]);
        let seen = seen(&page.html);
        assert_eq!(
            [&seen["main"], &seen["frame"], &seen["worker"]],
            [&expected; 3],
            "{seen}"
        );
        assert_eq!(seen["ice"], json!([]), "WebRTC gathered an address");
        assert!(out_of_process_frames(&browser, &context.id) > 0);
    }
}

/// The iframes of the context that run in a process of their own, which only the overrides
/// set on their own target reach.
fn out_of_process_frames(browser: &Browser, context: &str) -> usize {
    let mut connection = browser.connection.clone();
    let targets = connection
        .call("Target.getTargets", json!({}), None)
        .unwrap();
    let targets = targets["targetInfos"].as_array().unwrap();
    let frame =
        |target: &&Value| target["type"] == "iframe" && target["browserContextId"] == context;
    targets.iter().filter(frame).count()
}

#[test]
fn a_proxied_context_sends_its_language_in_every_request() {
    let origin = Origin::start();
    let upstream = Proxy::http(origin.address);
    let browser = Browser::launch(&Launch::default()).unwrap();
    let context = browser
        .context(Context {
            proxy: Some(upstream.url(USER, PASSWORD)),
            timezone: Some("Europe/Paris".to_owned()),
            locale: Some("fr-FR".to_owned()),
            ..Context::default()
        })
        .unwrap();
    let page = context.read("http://shop.test/", SECONDS).unwrap();
    assert!(
        page.html.contains("<title>Europe/Paris fr-FR</title>"),
        "{}",
        page.html
    );
    let requests = origin.requests();
    let language = |head: &String| {
        head.lines().find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("accept-language: ")
                .map(str::to_owned)
        })
    };
    let heads = requests.iter().filter(|head| !head.is_empty());
    let languages: Vec<Option<String>> = heads.map(language).collect();
    assert_ne!(languages, Vec::<Option<String>>::new());
    assert!(
        languages
            .iter()
            .all(|sent| sent.as_deref() == Some("fr-fr,fr;q=0.9")),
        "{requests:#?}"
    );
}
