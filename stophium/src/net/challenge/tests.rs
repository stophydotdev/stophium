use std::time::Duration;

use serde_json::{Value, json};

use super::{Challenge, Page, markers};
use crate::cli::challenge::{check, duration, named};
use crate::cli::commands::{self, Move};
use crate::cli::testing::{self, Session, options};
use crate::failure::{Code, Ran};

/// Pages that answer as each kind of challenge would. `/clears` drops its marker after 400 ms,
/// as a challenge a good fingerprint passes does.
fn pages(path: &str, _: u16) -> String {
    let refused = |headers: &str, body: &str| {
        let head = "HTTP/1.1 403 Forbidden\r\nContent-Type: text/html\r\nConnection: close";
        format!("{head}\r\n{headers}\r\n{body}")
    };
    match path {
        "/turnstile" => refused(
            "Server: cloudflare\r\ncf-mitigated: challenge\r\n",
            "<title>Just a moment...</title><div class=cf-turnstile></div>",
        ),
        "/mitigated" => refused("cf-mitigated: challenge\r\n", "<p>One moment</p>"),
        "/akamai" => refused("Set-Cookie: _abck=0~-1~YAAQ; Path=/\r\n", "Access Denied"),
        "/fastly" => "<title>Client Challenge</title>\
                      <link href=/_fs-ch-1T1wmsGaOgGaSxcX/assets/styles.css rel=stylesheet>"
            .to_owned(),
        "/titled" => "<title>Client Challenge</title>\
                      <link href=/styles.css?next=/_fs-ch-1T1wmsGaOgGaSxcX/ rel=stylesheet>\
                      <script src=/app.js?from=/_fs-ch-1T1wmsGaOgGaSxcX/></script>"
            .to_owned(),
        "/clears" => "<title>Just a moment...</title><script>setTimeout(() => \
                      { document.title = 'Shop'; }, 400)</script>"
            .to_owned(),
        _ => "<title>Shop</title><h1>Shop</h1>".to_owned(),
    }
}

#[test]
fn open_fails_on_a_challenge_that_stays_and_says_when_one_clears() {
    let session = Session::new();
    let port = testing::serve(pages);
    let url = |path: &str| format!("http://127.0.0.1:{port}{path}");
    let open = |path, wait| commands::open(&session.context, &url(path), &options(), wait);
    let checked = || check(&session.context).unwrap().text;

    let plain = open("/plain", Duration::from_secs(5)).unwrap();
    assert!(plain.json.get("challenge").is_none(), "{}", plain.json);
    assert_eq!(checked(), "none");

    let stayed = open("/turnstile", Duration::from_millis(600)).unwrap_err();
    assert_eq!((stayed.code, stayed.ran), (Code::Challenged, Ran::Yes));
    let mut reported = stayed.json()["error"]["challenge"].take();
    let waited = reported["waited_ms"].take().as_u64().unwrap();
    let expected = json!({"vendor": "cloudflare", "kind": "turnstile", "cleared": false,
        "waited_ms": null});
    assert!(reported == expected && waited >= 600, "{reported}");
    let turnstile = url("/turnstile");
    let at = format!("challenged by cloudflare (turnstile) at {turnstile}");
    assert!(stayed.message.starts_with(&at), "{}", stayed.message);
    assert_eq!(checked(), "cloudflare (turnstile)");
    let reloaded = commands::travel(&session.context, Move::Reload, Duration::ZERO);
    assert_eq!(reloaded.unwrap_err().code, Code::Challenged);

    let kind = |path| open(path, Duration::ZERO).unwrap_err().json()["error"]["challenge"].take();
    assert_eq!(
        kind("/mitigated")["kind"],
        "challenge",
        "from the header alone"
    );
    assert_eq!(kind("/akamai")["vendor"], "akamai", "from the cookie alone");
    assert_eq!(kind("/fastly")["vendor"], "fastly", "with a 200 status");
    let titled = open("/titled", Duration::ZERO).unwrap();
    assert!(
        titled.json.get("challenge").is_none(),
        "its path only in a query is no sign"
    );

    let cleared = open("/clears", Duration::from_secs(5)).unwrap();
    let challenge = &cleared.json["challenge"];
    assert!(challenge["cleared"] == true && challenge["waited_ms"].as_u64() >= Some(300));
    assert!(
        cleared
            .text
            .contains("\nchallenge cleared by itself after ")
    );
}

/// Every marker has a sign known before the document is read: a status, a header or a
/// title. So a page whose response and title rule every marker out needs no DOM read.
#[test]
fn every_marker_shows_in_the_response_or_title_too() {
    let bare = markers()
        .into_iter()
        .filter(|marker| marker.status.is_empty() && marker.header.is_none())
        .filter(|marker| marker.title.is_none());
    let bare: Vec<String> = bare.map(|marker| marker.vendor).collect();
    assert_eq!(bare, Vec::<String>::new());
}

/// Signs count only with their statuses and each other; before the document is read, only a
/// page whose response and title leave a marker possible needs it read. Durations take whole
/// milliseconds or seconds.
#[test]
fn markers_need_every_sign_and_durations_take_ms_or_s() {
    let table = markers();
    assert_eq!(table.len(), 20);
    let shown = |headers: Value, status, cookies: &str, selector: &str| {
        let at = table
            .iter()
            .position(|marker| marker.element.as_deref() == Some(selector));
        let mut page = Page::default();
        (page.headers, page.status, page.cookies) = (headers, status, cookies.to_owned());
        page.matched = (0..table.len()).map(|index| Some(index) == at).collect();
        page.marker().map_or_else(
            || "none".to_owned(),
            |marker| named(&Challenge::new(marker, false, Duration::ZERO)),
        )
    };
    let turnstile = ".cf-turnstile, input[name='cf-turnstile-response']";
    let incapsula = "iframe[src*='/_Incapsula_Resource']";
    let cloudflare = json!({"Server": "cloudflare", "CF-RAY": "8f0-AMS"});
    let akamai = "ak_bmsc=1; bm_sz=ABCD~1";
    let found = [
        shown(json!({}), 403, "", turnstile),
        shown(json!({}), 200, "", turnstile),
        shown(cloudflare.clone(), 200, "", ""),
        shown(cloudflare, 503, "", ""),
        shown(json!({"cf-mitigated": "challenge"}), 403, "", ""),
        shown(json!({}), 200, "", incapsula),
        shown(json!({"X-Iinfo": "12-345 0NNN"}), 200, "", incapsula),
        shown(json!({}), 403, akamai, ""),
        shown(json!({}), 200, akamai, ""),
    ];
    let expected = "cloudflare (turnstile), none, none, cloudflare (block), cloudflare \
                    (challenge), none, imperva (block), akamai (block), none";
    assert_eq!(found.join(", "), expected);

    let outside = |headers, status, title: &str| {
        let mut page = Page::default();
        (page.headers, page.status, page.title) = (headers, status, title.to_owned());
        page.marker().is_some()
    };
    let server = json!({"server": "cloudflare"});
    assert!(!outside(server.clone(), 200, "Shop") && outside(server, 403, "Shop"));
    assert!(outside(json!({}), 200, "Just a moment...") && outside(json!({}), 202, "Shop"));
    assert!(outside(json!({"x-iinfo": "1"}), 200, "Shop"));

    assert_eq!(duration("15s"), Ok(Duration::from_secs(15)));
    assert_eq!(duration("500ms"), Ok(Duration::from_millis(500)));
    assert!(duration("15").is_err() && duration("1.5s").is_err());
}
