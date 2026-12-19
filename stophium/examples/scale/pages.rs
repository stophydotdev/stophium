//! The pages the local site serves, by host and path: light articles, heavy script-built shops
//! with images, a font, a video, ads and trackers, and pages behind a `DataDome`-style challenge,
//! half of which clear by themselves.

use std::fmt::Write as _;
use std::fs;
use std::sync::OnceLock;

/// A response: status, extra header lines, content type and body.
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) headers: &'static str,
    pub(crate) kind: &'static str,
    pub(crate) body: Vec<u8>,
}

impl Response {
    fn ok(kind: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            headers: "",
            kind,
            body: body.into(),
        }
    }
}

const HTML: &str = "text/html; charset=utf-8";
const SCRIPT: &str = "text/javascript";

/// The page for `host` and `path`. Every host the proxy sends here that is not named below
/// gets the tracker script, as ad and tracker hosts do.
pub(crate) fn page(host: &str, path: &str) -> Response {
    let path = path.split('?').next().unwrap_or(path);
    match (host.split(':').next().unwrap_or(host), path) {
        (_, "/style.css") => Response::ok("text/css", style()),
        (_, "/app.js") => Response::ok(SCRIPT, app().as_bytes()),
        (_, "/font.ttf") => Response::ok("font/ttf", font()),
        (_, "/clip.mp4") => Response::ok("video/mp4", noise(2 << 20, 7)),
        (_, image) if image.starts_with("/img/") => Response::ok("image/bmp", bitmap(image)),
        ("light.test", "/") | ("challenge.test", "/passed") => Response::ok(HTML, light()),
        ("heavy.test", "/") => Response::ok(HTML, heavy()),
        ("ads.test", _) => Response::ok(HTML, ad()),
        ("challenge.test", _) => Response {
            status: 403,
            headers: "x-datadome: protected\r\nset-cookie: datadome=bench; path=/\r\n",
            kind: HTML,
            body: challenge().into(),
        },
        ("geo.captcha-delivery.com", _) => Response::ok(HTML, captcha()),
        _ => Response::ok(SCRIPT, tracker()),
    }
}

fn article(paragraphs: usize) -> String {
    let mut text = String::new();
    for index in 0..paragraphs {
        write!(
            text,
            "<p>Paragraph {index}: stock, delivery and prices change every hour, so the shop \
             lists each item with its price, rating and the stores that carry it today.</p>"
        )
        .ok();
    }
    text
}

fn light() -> String {
    format!(
        "<!doctype html><html><head><title>Article</title><link rel=stylesheet \
         href=/style.css></head><body><h1>Article</h1><img src=/img/100x80-a.bmp>{}\
         <img src=/img/100x80-b.bmp></body></html>",
        article(120)
    )
}

fn heavy() -> String {
    let mut images = String::new();
    for index in 0..12 {
        write!(images, "<img src=/img/400x300-{index}.bmp>").ok();
    }
    format!(
        "<!doctype html><html><head><title>Shop</title><link rel=stylesheet href=/style.css>\
         <style>@font-face{{font-family:Shop;src:url(/font.ttf)}}body{{font-family:Shop}}\
         </style><script src=http://www.google-analytics.com/analytics.js></script>\
         <script src=http://securepubads.g.doubleclick.net/tag/js/gpt.js></script>\
         <script src=http://connect.facebook.net/en_US/fbevents.js></script></head><body>\
         <h1>Shop</h1>{images}<video src=/clip.mp4 autoplay muted></video>\
         <iframe src=http://ads.test/frame width=300 height=250></iframe>{}\
         <script src=/app.js></script></body></html>",
        article(300)
    )
}

fn ad() -> String {
    "<!doctype html><title>Ad</title><img src=/img/300x250-ad.bmp>\
     <script src=http://securepubads.g.doubleclick.net/tag/js/gpt.js></script>"
        .to_owned()
}

fn challenge() -> &'static str {
    "<!doctype html><html><head><title>example.com</title>\
     <script src=http://js.datadome.co/tags.js></script></head><body>\
     <iframe src=\"http://geo.captcha-delivery.com/interstitial/?initialCid=bench\" \
     width=100% height=600></iframe><script>if (location.search.includes('clears')) \
     setTimeout(() => location.href = '/passed', 1500)</script></body></html>"
}

fn captcha() -> String {
    format!(
        "<!doctype html><title>DataDome</title><script>{}</script>",
        tracker()
    )
}

/// About 1.4 MB of script that keeps a catalog in memory and builds 3,000 cards from it.
fn app() -> &'static str {
    static APP: OnceLock<String> = OnceLock::new();
    APP.get_or_init(|| {
        let mut app = String::from("window.APP=[];");
        for id in 0..20_000_u32 {
            let price = id * 7 % 1000;
            write!(
                app,
                "APP.push({{id:{id},name:'item {id}',tags:['a{id}','b{id}'],price:{price}}});"
            )
            .ok();
        }
        app.push_str(
            "const root=document.createElement('div');document.body.append(root);\
             for(const item of APP.slice(0,3000)){const card=document.createElement('div');\
             card.className='card';card.innerHTML='<h3>'+item.name+'</h3><p>'+\
             item.tags.join(', ')+' $'+item.price+'</p>';root.append(card)}",
        );
        app
    })
}

/// About 100 KB of script, as an ad or analytics tag weighs.
fn tracker() -> &'static str {
    static TRACKER: OnceLock<String> = OnceLock::new();
    TRACKER.get_or_init(|| {
        let mut script = String::from("window.TAG=[];");
        for id in 0..2_000_u32 {
            write!(
                script,
                "TAG.push({{event:'view',at:{id},screen:screen.width}});"
            )
            .ok();
        }
        script
    })
}

fn style() -> String {
    let mut css = String::from("body{margin:2em;line-height:1.5}");
    for index in 0..200 {
        write!(css, ".card:nth-child({index}){{padding:{}px}}", index % 9).ok();
    }
    css
}

fn font() -> Vec<u8> {
    let path = "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf";
    fs::read(path).unwrap_or_else(|_| noise(300 << 10, 3))
}

/// A 24-bit BMP of noise, sized by a `/img/<width>x<height>-<tag>.bmp` path.
fn bitmap(path: &str) -> Vec<u8> {
    let size = path.trim_start_matches("/img/");
    let (width, rest) = size.split_once('x').unwrap_or(("64", "64"));
    let height: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let width: u32 = width.parse().unwrap_or(64);
    let height: u32 = height.parse().unwrap_or(64);
    let row = (width * 3).div_ceil(4) * 4;
    let pixels = row * height;
    let mut bmp = Vec::new();
    bmp.extend_from_slice(b"BM");
    for field in [54 + pixels, 0, 54, 40, width, height] {
        bmp.extend_from_slice(&field.to_le_bytes());
    }
    bmp.extend_from_slice(&1_u16.to_le_bytes());
    bmp.extend_from_slice(&24_u16.to_le_bytes());
    for field in [0, pixels, 2835, 2835, 0, 0] {
        bmp.extend_from_slice(&field.to_le_bytes());
    }
    let seed = path.bytes().map(u64::from).sum();
    bmp.extend(noise(usize::try_from(pixels).unwrap_or(0), seed));
    bmp
}

/// Bytes that do not compress, from a seed.
fn noise(length: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    (0..length)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state.to_be_bytes().first().copied().unwrap_or(0)
        })
        .collect()
}
