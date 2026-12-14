use super::{Page, Scope, detect, possible, selectors, table};

/// The entry a caller with a browser gets: cookies and elements were read from the document.
#[expect(
    clippy::too_many_arguments,
    reason = "one argument per input the table reads keeps each case on one line"
)]
fn browser(
    status: u16,
    headers: &[(&str, &str)],
    cookies: &[&str],
    title: &str,
    dom: &[&str],
) -> String {
    let page = Page {
        status,
        headers,
        cookies: Some(cookies),
        title,
        html: None,
        dom: Some(dom),
    };
    named(&page, Scope::Vendors)
}

/// The entry a caller with a response alone gets.
fn response(status: u16, headers: &[(&str, &str)], html: &str) -> String {
    let page = Page {
        status,
        headers,
        html: Some(html),
        ..Page::default()
    };
    named(&page, Scope::Heuristics)
}

fn named(page: &Page<'_>, scope: Scope) -> String {
    detect(page, scope).map_or_else(
        || "none".to_owned(),
        |entry| format!("{} {}", entry.vendor, entry.kind),
    )
}

fn words(count: usize) -> String {
    "word ".repeat(count)
}

#[test]
fn every_entry_cites_a_source_and_reads_an_input() {
    let entries = table();
    assert_eq!(entries.len(), 61);
    for entry in entries {
        assert!(
            entry.source.starts_with("https://"),
            "{} {}",
            entry.vendor,
            entry.kind
        );
        assert!(
            !entry.inputs().is_empty(),
            "{} {}",
            entry.vendor,
            entry.kind
        );
        let texts = entry.html.iter().chain(&entry.html_not).chain(&entry.text);
        for text in texts {
            assert_eq!(
                text,
                &text.to_lowercase(),
                "{text} is matched against lower case"
            );
        }
    }
}

#[test]
fn a_browser_reads_each_vendor_of_stophiums_table() {
    let cloudflare = [("Server", "cloudflare"), ("CF-RAY", "8f0-AMS")];
    let turnstile = ".cf-turnstile, input[name='cf-turnstile-response']";
    let incapsula = "iframe[src*='/_Incapsula_Resource']";
    let fastly = "link[href^='/_fs-ch-'], script[src^='/_fs-ch-']";
    let hold = "meta[name='description'][content='px-captcha'], #px-captcha";
    let akamai = ["ak_bmsc", "bm_sz"];
    let found = [
        browser(403, &[], &[], "", &[turnstile]),
        browser(200, &[], &[], "", &[turnstile]),
        browser(200, &cloudflare, &[], "", &[]),
        browser(503, &cloudflare, &[], "", &[]),
        browser(403, &[("cf-mitigated", "challenge")], &[], "", &[]),
        browser(200, &[], &[], "Just a moment...", &[]),
        browser(403, &[], &[], "", &["iframe[src*='captcha-delivery.com']"]),
        browser(403, &[], &[], "", &[hold]),
        browser(403, &[], &["_px3"], "", &[]),
        browser(200, &[("X-Iinfo", "12-345 0NNN")], &[], "", &[incapsula]),
        browser(200, &[("x-amzn-waf-action", "captcha")], &[], "", &[]),
        browser(403, &[], &[], "", &["iframe[src*='hcaptcha.com']"]),
        browser(403, &[], &[], "", &["iframe[src*='/recaptcha/']"]),
        browser(200, &[], &[], "Client Challenge", &[fastly]),
        browser(403, &[], &akamai, "", &[]),
        browser(200, &[], &akamai, "", &[]),
        browser(200, &[], &[], "Client Challenge", &[]),
    ];
    let expected = "cloudflare turnstile, none, none, cloudflare block, cloudflare challenge, \
                    cloudflare js, datadome captcha, perimeterx press-and-hold, \
                    perimeterx block, imperva block, aws-waf captcha, hcaptcha captcha, \
                    recaptcha captcha, fastly challenge, akamai block, none, none";
    assert_eq!(found.join(", "), expected);
}

#[test]
fn a_response_alone_reads_each_vendor_of_stophys_table() {
    let html = |status, markup: &str| response(status, &[], markup);
    let found = [
        html(200, "<p>Pardon Our Interruption</p>"),
        html(200, "<div id=\"sec-if-cpt-container\"></div>"),
        html(200, "<script>window._cf_chl_opt = {}</script>"),
        html(200, "<span class=\"cf-error-code\">1020</span>"),
        html(200, "<div id=\"px-captcha\"></div>"),
        html(
            200,
            "<iframe src=\"https://geo.captcha-delivery.com/captcha/\">",
        ),
        html(200, "<p>Incapsula incident ID: 1</p>"),
        html(200, "<p>Sucuri WebSite Firewall</p>"),
        html(200, "<script src=\"/.well-known/sgcaptcha/\"></script>"),
        html(200, "<script>KPSDK.scriptStart = KPSDK.now();</script>"),
        html(200, "<script>window.gokuProps = {};</script>"),
        html(200, "<div id=\"anubis_challenge\"></div>"),
        html(200, "<script src=\"/hcdn-cgi/jschallenge\"></script>"),
        html(200, "<script src=\"/.safeline/challenge/x.js\"></script>"),
        html(200, "<a href=\"/httpservice/retry/enablejs\">"),
        html(200, "<input name=\"x5secdata\">"),
        html(200, "<form action=\"/errors/validateCaptcha\"></form>"),
        html(200, "<p>Blocked by network security.</p>"),
        html(200, "<link href=/_fs-ch-1/assets.css>"),
        html(403, "<script>window._pxAppId = 'PX1';</script>"),
        html(
            200,
            "<script src=\"https://x.awswaf.com/a/challenge.js\"></script>",
        ),
        html(200, "<p>Reference #18.2c1c1160.1700000000.5a2f</p>"),
        html(200, "<div class=\"g-recaptcha\"></div>"),
        html(200, "<div class='h-captcha'></div>"),
        html(
            200,
            "<p>Please wait.</p><script src=_Incapsula_Resource></script>",
        ),
        html(
            200,
            "<script src=\"https://challenges.cloudflare.com/turnstile/v0/api.js\"></script>",
        ),
        html(200, "<title>Just a moment...</title>"),
    ];
    let expected = "imperva challenge, akamai challenge, cloudflare challenge, cloudflare block, \
                    perimeterx challenge, datadome challenge, imperva block, sucuri block, \
                    siteground challenge, kasada challenge, aws-waf challenge, anubis challenge, \
                    hostinger challenge, safeline challenge, google challenge, aliexpress challenge, \
                    amazon challenge, reddit block, fastly challenge, perimeterx challenge, \
                    aws-waf challenge, akamai block, recaptcha challenge, hcaptcha challenge, \
                    imperva challenge, cloudflare turnstile, cloudflare js";
    assert_eq!(found.join(", "), expected);

    let sent = |name: &str, value: &str| response(200, &[(name, value)], "<p>Shop</p>");
    let headers = [
        sent("x-vercel-mitigated", "challenge"),
        sent("X-Kasada-Challenge", "1"),
        sent("x-datadome-cid", "AHrlq"),
        sent("x-amzn-waf-action", "block"),
        sent("x-vercel-mitigated", "deny"),
    ];
    let by_header =
        "vercel challenge, kasada challenge, datadome challenge, aws-waf challenge, none";
    assert_eq!(headers.join(", "), by_header);
}

#[test]
fn thin_pages_and_bare_statuses_are_guesses_only_for_a_response() {
    let shop = format!("<title>Shop</title><h1>Shop</h1>{}", words(400));
    let busy = format!("<p>Access denied</p>{}", words(30));
    let found = [
        response(200, &[], "<title>Shop</title><body>Access denied</body>"),
        response(200, &[], "<body>Too many requests</body>"),
        response(200, &[], "<body>Please verify you are human</body>"),
        response(200, &[], "<body>Ich bin kein Roboter</body>"),
        response(200, &[], "<title>Sina Visitor System</title>"),
        response(429, &[], "<p>Shop</p>"),
        response(403, &[], "<p>Shop</p>"),
        response(200, &[], &shop),
        response(200, &[], &busy),
        response(
            403,
            &[],
            &format!("{shop}<script>window.gokuProps = {{}};</script>"),
        ),
        response(
            200,
            &[],
            "<script>var access = 'Access denied';</script><p>Shop</p>",
        ),
    ];
    let expected = "generic block, generic rate-limit, generic challenge, generic challenge, \
                    weibo challenge, generic rate-limit, generic block, none, none, \
                    aws-waf challenge, none";
    assert_eq!(found.join(", "), expected);

    let page = Page {
        status: 403,
        html: Some("<p>Access denied</p>"),
        ..Page::default()
    };
    assert_eq!(named(&page, Scope::Vendors), "none");
}

#[test]
fn a_long_page_is_read_from_its_ends() {
    let middle = words(30_000);
    let ends = |head: &str, tail: &str| response(200, &[], &format!("{head}{middle}{tail}"));
    assert_eq!(
        ends("<p>Pardon Our Interruption</p>", ""),
        "imperva challenge"
    );
    assert_eq!(
        ends("", "<p>Pardon Our Interruption</p>"),
        "imperva challenge"
    );
    let hidden = format!(
        "<p>Shop</p>{}<p>Pardon Our Interruption</p>{}",
        words(10_000),
        words(10_000)
    );
    assert_eq!(response(200, &[], &hidden), "none");
}

#[test]
fn unread_cookies_and_elements_may_yet_show() {
    let outside = |status, headers: &[(&str, &str)], title| {
        let page = Page {
            status,
            headers,
            title,
            ..Page::default()
        };
        possible(&page, Scope::Vendors)
    };
    let server = [("server", "cloudflare")];
    assert!(!outside(200, &server, "Shop") && outside(403, &server, "Shop"));
    assert!(outside(200, &[], "Just a moment...") && outside(202, &[], "Shop"));
    assert!(outside(200, &[("x-iinfo", "1")], "Shop") && !outside(200, &[], "Shop"));
    assert!(selectors().contains(&"form#challenge-form"));
}
