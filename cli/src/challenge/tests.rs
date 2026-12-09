use std::time::Duration;

use super::{check, duration};
use crate::commands::{self, Move};
use crate::failure::{Code, Ran};
use crate::testing::{self, Session, options};

/// Pages that answer as each kind of challenge would. `/clears` drops its marker after 400 ms,
/// as a challenge a good fingerprint passes does.
fn pages(path: &str, _: u16) -> String {
    let refused = |headers: &str, body: &str| {
        format!(
            "HTTP/1.1 403 Forbidden\r\n{headers}Content-Type: text/html\r\nConnection: close\r\n\r\n{body}"
        )
    };
    match path {
        "/turnstile" => refused(
            "Server: cloudflare\r\ncf-mitigated: challenge\r\n",
            "<title>Just a moment...</title><div class=cf-turnstile></div>",
        ),
        "/mitigated" => refused("cf-mitigated: challenge\r\n", "<p>One moment</p>"),
        "/akamai" => refused("Set-Cookie: _abck=0~-1~YAAQ; Path=/\r\n", "Access Denied"),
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

    let plain = open("/plain", Duration::from_secs(5)).unwrap();
    assert!(plain.json.get("challenge").is_none(), "{}", plain.json);
    assert_eq!(check(&session.context).unwrap().text, "none");

    let stayed = open("/turnstile", Duration::from_millis(600)).unwrap_err();
    assert_eq!((stayed.code, stayed.ran), (Code::Challenged, Ran::Yes));
    let reported = &stayed.json()["error"]["challenge"];
    assert_eq!(
        (&reported["vendor"], &reported["kind"], &reported["cleared"]),
        (&"cloudflare".into(), &"turnstile".into(), &false.into())
    );
    assert!(reported["waited_ms"].as_u64().unwrap() >= 600);
    let at = format!(
        "challenged by cloudflare (turnstile) at {}",
        url("/turnstile")
    );
    assert!(stayed.message.starts_with(&at), "{}", stayed.message);
    assert_eq!(
        check(&session.context).unwrap().text,
        "cloudflare (turnstile)"
    );
    let reloaded = commands::travel(&session.context, Move::Reload, Duration::ZERO);
    assert_eq!(reloaded.unwrap_err().code, Code::Challenged);

    let kind = |path| open(path, Duration::ZERO).unwrap_err().json()["error"]["challenge"].clone();
    assert_eq!(
        kind("/mitigated")["kind"],
        "challenge",
        "from the header alone"
    );
    assert_eq!(kind("/akamai")["vendor"], "akamai", "from the cookie alone");

    let cleared = open("/clears", Duration::from_secs(5)).unwrap();
    assert_eq!(cleared.json["challenge"]["cleared"], true);
    assert!(cleared.json["challenge"]["waited_ms"].as_u64().unwrap() >= 300);
    assert!(
        cleared
            .text
            .contains("\nchallenge cleared by itself after ")
    );
}

#[test]
fn durations_take_milliseconds_or_seconds() {
    assert_eq!(duration("15s"), Ok(Duration::from_secs(15)));
    assert_eq!(duration("500ms"), Ok(Duration::from_millis(500)));
    assert!(duration("15").is_err());
    assert!(duration("1.5s").is_err());
}
