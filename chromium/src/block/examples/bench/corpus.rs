//! The requests the bench asks about: page views of news and shopping sites, each loading the
//! site's own assets, shared libraries and fonts, ad and tracker scripts, and beacons and
//! images whose URLs are new on every view. Or a capture, one `url<TAB>source<TAB>kind` per line.

use std::fs;

/// One request as the browser describes it: its URL, the origin that made it, and its kind.
pub(crate) struct Ask {
    pub(crate) url: String,
    pub(crate) source: String,
    pub(crate) kind: &'static str,
}

const SITES: &[&str] = &[
    "www.cnn.com",
    "www.bbc.co.uk",
    "www.nytimes.com",
    "www.theguardian.com",
    "www.reuters.com",
    "www.washingtonpost.com",
    "www.forbes.com",
    "www.bloomberg.com",
    "www.espn.com",
    "www.imdb.com",
    "www.walmart.com",
    "www.target.com",
    "www.bestbuy.com",
    "www.ebay.com",
    "www.etsy.com",
    "www.wired.com",
    "www.theverge.com",
    "www.techradar.com",
    "www.allrecipes.com",
    "www.weather.com",
    "www.zillow.com",
    "www.tripadvisor.com",
    "www.booking.com",
    "www.spiegel.de",
    "www.lemonde.fr",
    "www.corriere.it",
    "www.elpais.com",
    "www.abc.net.au",
    "www.asahi.com",
    "www.marca.com",
];

/// Scripts, styles and fonts every view of every site loads, as `(url, kind)`.
const SHARED: &[(&str, &str)] = &[
    (
        "https://fonts.googleapis.com/css2?family=Inter:wght@400;700&display=swap",
        "stylesheet",
    ),
    (
        "https://fonts.gstatic.com/s/inter/v13/UcCO3FwrK3iLTeHuS_fvQtMwCp50KnMw2boKoduKmMEVuLyfAZ9hiA.woff2",
        "font",
    ),
    (
        "https://cdnjs.cloudflare.com/ajax/libs/jquery/3.7.1/jquery.min.js",
        "script",
    ),
    (
        "https://cdn.jsdelivr.net/npm/swiper@11.1.4/swiper-bundle.min.js",
        "script",
    ),
    (
        "https://www.googletagmanager.com/gtm.js?id=GTM-5XQ2KD",
        "script",
    ),
    (
        "https://securepubads.g.doubleclick.net/tag/js/gpt.js",
        "script",
    ),
    ("https://connect.facebook.net/en_US/fbevents.js", "script"),
    ("https://static.ads-twitter.com/uwt.js", "script"),
    ("https://sb.scorecardresearch.com/beacon.js", "script"),
    ("https://c.amazon-adsystem.com/aax2/apstag.js", "script"),
    (
        "https://www.google.com/recaptcha/api.js?render=explicit",
        "script",
    ),
    (
        "https://cdn.cookielaw.org/scripttemplates/otSDKStub.js",
        "script",
    ),
    ("https://js.hs-scripts.com/4426101.js", "script"),
    ("https://static.chartbeat.com/js/chartbeat.js", "script"),
    (
        "https://cdn.taboola.com/libtrc/unip/1180012/tfa.js",
        "script",
    ),
    ("https://player.vimeo.com/api/player.js", "script"),
];

/// Requests whose URL is new on every view: `{}` takes a random number.
const FRESH: &[(&str, &str)] = &[
    (
        "https://www.google-analytics.com/g/collect?v=2&tid=G-7Y2LQ9&cid={}&_p={}&en=page_view",
        "ping",
    ),
    (
        "https://www.facebook.com/tr/?id=114433&ev=PageView&noscript=1&ts={}",
        "image",
    ),
    (
        "https://bat.bing.com/action/0?ti=5050&tm=gtm002&Ver=2&mid={}&evt=pageLoad",
        "image",
    ),
    (
        "https://pagead2.googlesyndication.com/pagead/ads?client=ca-pub-{}&output=html",
        "subdocument",
    ),
    ("https://ib.adnxs.com/ut/v3/prebid?id={}", "xmlhttprequest"),
    (
        "https://securepubads.g.doubleclick.net/gampad/ads?pvsid={}&correlator={}",
        "xmlhttprequest",
    ),
    (
        "https://px.ads.linkedin.com/collect/?pid=21123&fmt=gif&time={}",
        "image",
    ),
    (
        "https://ping.chartbeat.net/ping?h=site&p=%2F&u={}&d=site&g=1234",
        "image",
    ),
    (
        "https://trc.taboola.com/unip/log/3/available?route={}",
        "ping",
    ),
    ("https://i.ytimg.com/vi/{}/hqdefault.jpg", "image"),
];

/// The site's own requests: `{}` is the site, `{}` after it a random number.
const OWN: &[(&str, &str, bool)] = &[
    ("https://{}/assets/app.4f9a2c71.js", "script", false),
    ("https://{}/assets/vendor.81d3e0aa.js", "script", false),
    ("https://{}/assets/main.c09e17b2.css", "stylesheet", false),
    ("https://{}/fonts/brand-regular.woff2", "font", false),
    ("https://{}/images/logo.svg", "image", false),
    ("https://{}/favicon.ico", "image", false),
    (
        "https://{}/api/v2/session?client=web",
        "xmlhttprequest",
        false,
    ),
    (
        "https://{}/images/2026/12/hero-{}.jpg?w=1280&q=80",
        "image",
        true,
    ),
    (
        "https://{}/images/2026/12/card-{}.webp?w=640",
        "image",
        true,
    ),
    (
        "https://{}/images/2026/12/thumb-{}.jpg?w=320",
        "image",
        true,
    ),
    (
        "https://{}/api/v2/article/{}/comments?limit=20",
        "xmlhttprequest",
        true,
    ),
    ("https://{}/ads/slot-{}/banner.js", "script", true),
    ("https://{}/track/pageview?id={}", "ping", true),
];

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// The requests of one view of `site`.
fn view_of(site: &str, view: usize, random: &mut Random, hosts: &[String]) -> Vec<Ask> {
    let mut asks = Vec::new();
    let source = format!("https://{site}/");
    let mut ask = |url: String, kind: &'static str| {
        let source = source.clone();
        asks.push(Ask { url, source, kind });
    };
    for (template, kind, fresh) in OWN {
        let number = random.next() % 1_000_000 * u64::from(*fresh);
        let mut values = [site.to_owned(), number.to_string()].into_iter();
        ask(fill(template, &mut values), kind);
    }
    for (url, kind) in SHARED {
        ask((*url).to_owned(), kind);
    }
    for (template, kind) in FRESH {
        let mut values = std::iter::repeat_with(|| random.next().to_string());
        ask(fill(template, &mut values), kind);
    }
    let picked = (0..8).filter_map(|_| {
        let index = usize::try_from(random.next()).ok()? % hosts.len().max(1);
        hosts.get(index)
    });
    for host in picked {
        ask(format!("https://{host}/js/tag.js?v={view}"), "script");
    }
    asks
}

fn fill(template: &str, values: &mut impl Iterator<Item = String>) -> String {
    let mut parts = template.split("{}");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str(&values.next().unwrap_or_default());
        out.push_str(part);
    }
    out
}

/// `views` page views of each site, with the tracker hosts the lists name mixed in. Each
/// site's views come one after another, as an agent works through a site; `interleave` takes
/// the sites in turn instead, so a site comes back only after every other site's requests.
pub(crate) fn views(views: usize, interleave: bool, list_hosts: &[String]) -> Vec<Ask> {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut asks = Vec::new();
    let order = (0..views).flat_map(|view| SITES.iter().map(move |site| (view, site)));
    let mut order: Vec<_> = order.collect();
    if !interleave {
        order.sort_by_key(|(_, site)| *site);
    }
    for (view, site) in order {
        asks.extend(view_of(site, view, &mut random, list_hosts));
    }
    asks
}

/// Hosts the lists block by name (`||host^`), for the tracker requests above.
pub(crate) fn list_hosts(lists: &[String]) -> Vec<String> {
    let mut hosts: Vec<String> = lists
        .iter()
        .flat_map(|list| list.lines())
        .filter_map(|line| line.strip_prefix("||")?.strip_suffix('^'))
        .filter(|host| host.contains('.') && !host.contains(['/', '*', '$']))
        .map(str::to_owned)
        .collect();
    hosts.sort_unstable();
    hosts.dedup();
    hosts
}

/// A capture, one `url<TAB>source<TAB>kind` per line.
pub(crate) fn read(path: &str) -> std::io::Result<Vec<Ask>> {
    let kinds = [
        "script",
        "stylesheet",
        "image",
        "font",
        "media",
        "subdocument",
        "xmlhttprequest",
        "ping",
        "object",
        "csp_report",
        "other",
    ];
    let text = fs::read_to_string(path)?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (url, source, kind) = (fields.next()?, fields.next()?, fields.next()?);
            let kind = kinds.iter().find(|known| **known == kind).copied()?;
            let (url, source) = (url.to_owned(), source.to_owned());
            Some(Ask { url, source, kind })
        })
        .collect())
}
