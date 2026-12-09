//! The signs that give each vendor's bot challenge away, as the vendor's docs or a public
//! writeup describe them; the pull request that adds an entry cites its source. The first
//! entry a page shows names its challenge, so the most telling ones come first.

use std::fmt;

use serde::Deserialize;
use serde_json::{Value, json};

/// One vendor's challenge: what the page shows when it is there.
pub(crate) struct Marker {
    pub(crate) vendor: &'static str,
    pub(crate) kind: &'static str,
    /// The signs that must all show, at most one of them an element.
    signs: &'static [Sign],
    /// The statuses the document must have come with for the signs to count; any when empty.
    statuses: &'static [u16],
}

enum Sign {
    /// A header of the response the document came in, by lower-case name, whose lower-case
    /// value holds this text.
    Header(&'static str, &'static str),
    /// A cookie the page can read whose name starts with this text.
    Cookie(&'static str),
    /// An element in the document that matches this CSS selector.
    Element(&'static str),
    /// The document's whole title.
    Title(&'static str),
}

use Sign::{Cookie, Element, Header, Title};

const ANY: &[u16] = &[];
const FORBIDDEN: &[u16] = &[403];
const REFUSED: &[u16] = &[403, 429, 503];

const fn marker(
    vendor: &'static str,
    kind: &'static str,
    signs: &'static [Sign],
    statuses: &'static [u16],
) -> Marker {
    Marker {
        vendor,
        kind,
        signs,
        statuses,
    }
}

/// Every marker, the most telling first. A `block` is a vendor's refusal without a challenge
/// page this table knows.
pub(crate) const MARKERS: &[Marker] = &[
    marker(
        "cloudflare",
        "turnstile",
        &[Element(
            ".cf-turnstile, input[name='cf-turnstile-response']",
        )],
        REFUSED,
    ),
    marker("cloudflare", "js", &[Title("Just a moment...")], ANY),
    marker(
        "cloudflare",
        "js",
        &[Element("form#challenge-form")],
        REFUSED,
    ),
    marker(
        "cloudflare",
        "challenge",
        &[Header("cf-mitigated", "challenge")],
        ANY,
    ),
    marker(
        "datadome",
        "device-check",
        &[Element(
            "iframe[src*='captcha-delivery.com'][src*='/interstitial/']",
        )],
        FORBIDDEN,
    ),
    marker(
        "datadome",
        "captcha",
        &[Element("iframe[src*='captcha-delivery.com']")],
        FORBIDDEN,
    ),
    marker(
        "perimeterx",
        "press-and-hold",
        &[Element(
            "meta[name='description'][content='px-captcha'], #px-captcha",
        )],
        FORBIDDEN,
    ),
    marker(
        "imperva",
        "block",
        &[
            Header("x-iinfo", ""),
            Element("iframe[src*='/_Incapsula_Resource']"),
        ],
        ANY,
    ),
    marker(
        "aws-waf",
        "captcha",
        &[Header("x-amzn-waf-action", "captcha")],
        ANY,
    ),
    marker(
        "aws-waf",
        "challenge",
        &[Header("x-amzn-waf-action", "challenge")],
        ANY,
    ),
    marker(
        "aws-waf",
        "captcha",
        &[Element("script[src$='/challenge.js']")],
        &[405],
    ),
    marker(
        "aws-waf",
        "challenge",
        &[Element("script[src$='/challenge.js']")],
        &[202],
    ),
    marker(
        "hcaptcha",
        "captcha",
        &[Element("iframe[src*='hcaptcha.com']")],
        REFUSED,
    ),
    marker(
        "recaptcha",
        "captcha",
        &[Element("iframe[src*='/recaptcha/']")],
        REFUSED,
    ),
    marker(
        "cloudflare",
        "block",
        &[Header("server", "cloudflare")],
        REFUSED,
    ),
    marker("datadome", "block", &[Header("x-datadome", "")], FORBIDDEN),
    marker("perimeterx", "block", &[Cookie("_px")], FORBIDDEN),
    marker("akamai", "block", &[Cookie("_abck")], FORBIDDEN),
    marker("akamai", "block", &[Cookie("bm_sz")], FORBIDDEN),
];

/// Each marker's CSS selector, or `None` for one without an element sign, in table order.
pub(crate) fn selectors() -> Vec<Option<&'static str>> {
    MARKERS
        .iter()
        .map(|marker| {
            marker.signs.iter().find_map(|sign| match sign {
                Element(selector) => Some(*selector),
                Header(..) | Cookie(_) | Title(_) => None,
            })
        })
        .collect()
}

/// What a page shows that can give a challenge away.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct Page {
    /// The headers of the response the document came in, when the command saw it come.
    #[serde(skip)]
    pub(crate) headers: Value,
    /// The status the document came with, or 0 when unknown.
    pub(crate) status: u16,
    pub(crate) title: String,
    /// The cookies the page can read, as `document.cookie` lists them.
    pub(crate) cookies: String,
    /// Whether each marker's selector matches, in table order.
    pub(crate) matched: Vec<bool>,
    pub(crate) url: String,
    /// Whether the document finished loading.
    pub(crate) ready: bool,
}

impl Page {
    /// The first marker the page shows.
    pub(crate) fn marker(&self) -> Option<&'static Marker> {
        MARKERS.iter().enumerate().find_map(|(index, marker)| {
            let matched = self.matched.get(index) == Some(&true);
            marker.shows(self, Some(matched)).then_some(marker)
        })
    }

    /// Whether some marker may show once the document is read, judged from the response and
    /// the title alone.
    pub(crate) fn may_show(&self) -> bool {
        MARKERS.iter().any(|marker| marker.shows(self, None))
    }

    fn header(&self, name: &str) -> Option<String> {
        let headers = self.headers.as_object()?;
        let (_, value) = headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))?;
        Some(value.as_str()?.to_ascii_lowercase())
    }
}

impl Marker {
    /// Whether the page shows every sign. `matched` says whether the marker's selector
    /// matches; it is `None` before the document is read, when element and cookie signs may
    /// yet show.
    fn shows(&self, page: &Page, matched: Option<bool>) -> bool {
        let status = self.statuses.is_empty() || self.statuses.contains(&page.status);
        status
            && self.signs.iter().all(|sign| match *sign {
                Header(name, text) => page.header(name).is_some_and(|value| value.contains(text)),
                Title(title) => page.title.trim() == title,
                Element(_) => matched.unwrap_or(true),
                Cookie(prefix) => {
                    matched.is_none()
                        || page
                            .cookies
                            .split(';')
                            .any(|cookie| cookie.trim_start().starts_with(prefix))
                }
            })
    }

    pub(crate) fn json(&self) -> Value {
        json!({"vendor": self.vendor, "kind": self.kind})
    }
}

impl fmt::Display for Marker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.vendor, self.kind)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{MARKERS, Page, selectors};

    fn shown(page: &Page) -> Option<String> {
        page.marker().map(ToString::to_string)
    }

    fn with(selector: &str, status: u16) -> Page {
        let at = selectors()
            .iter()
            .position(|known| *known == Some(selector));
        let matched = (0..MARKERS.len()).map(|index| Some(index) == at).collect();
        Page {
            status,
            matched,
            ..Page::default()
        }
    }

    #[test]
    fn signs_count_only_with_their_statuses_and_each_other() {
        let turnstile = ".cf-turnstile, input[name='cf-turnstile-response']";
        assert_eq!(
            shown(&with(turnstile, 403)).as_deref(),
            Some("cloudflare (turnstile)")
        );
        assert_eq!(
            shown(&with(turnstile, 200)),
            None,
            "a sign-in form's widget"
        );

        let cloudflare = |status| Page {
            headers: json!({"Server": "cloudflare", "CF-RAY": "8f0-AMS"}),
            status,
            ..Page::default()
        };
        assert_eq!(shown(&cloudflare(200)), None);
        assert_eq!(
            shown(&cloudflare(503)).as_deref(),
            Some("cloudflare (block)")
        );
        let mitigated = Page {
            headers: json!({"cf-mitigated": "challenge"}),
            ..cloudflare(403)
        };
        assert_eq!(shown(&mitigated).as_deref(), Some("cloudflare (challenge)"));

        let incapsula = with("iframe[src*='/_Incapsula_Resource']", 200);
        assert_eq!(shown(&incapsula), None, "without Imperva's header");
        let imperva = Page {
            headers: json!({"X-Iinfo": "12-345 0NNN"}),
            ..incapsula
        };
        assert_eq!(shown(&imperva).as_deref(), Some("imperva (block)"));

        let akamai = |status| Page {
            cookies: "ak_bmsc=1; bm_sz=ABCD~1".to_owned(),
            status,
            ..Page::default()
        };
        assert_eq!(shown(&akamai(403)).as_deref(), Some("akamai (block)"));
        assert_eq!(shown(&akamai(200)), None);
    }

    #[test]
    fn only_a_page_that_may_show_a_marker_needs_its_document_read() {
        let outside = |headers, status, title: &str| Page {
            headers,
            status,
            title: title.to_owned(),
            ..Page::default()
        };
        let cloudflare = json!({"server": "cloudflare"});
        assert!(!outside(cloudflare.clone(), 200, "Shop").may_show());
        assert!(outside(cloudflare, 403, "Shop").may_show());
        assert!(outside(json!({}), 200, "Just a moment...").may_show());
        assert!(outside(json!({"x-iinfo": "1"}), 200, "Shop").may_show());
        assert!(outside(json!({}), 202, "Shop").may_show());
    }
}
