use adblock::Engine;
use adblock::request::Request;
use std::ffi::{CStr, c_char};
use std::sync::LazyLock;

#[repr(align(8))]
struct Aligned<const N: usize>([u8; N]);

static RULES: &[u8] = &Aligned(*include_bytes!(concat!(env!("OUT_DIR"), "/rules.bin"))).0;

#[expect(unsafe_code, reason = "RULES never changes")]
static ENGINE: LazyLock<Engine> = LazyLock::new(|| {
    let mut engine = Engine::default();
    unsafe { engine.deserialize_from_owner(RULES) }
        .expect("the same adblock version compiled the embedded rules");
    engine
});

fn blocks(url: &str, source: &str, kind: &str) -> bool {
    kind != "document"
        && Request::new(url, source, kind, "")
            .is_ok_and(|request| ENGINE.check_network_request(&request).should_block())
}

/// Returns whether the request should be cancelled before network dispatch.
///
/// # Safety
/// Each non-null input must point to a readable NUL-terminated string for this call.
#[expect(
    unsafe_code,
    reason = "Chromium passes borrowed strings over the C ABI"
)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stophium_blocks(
    url: *const c_char,
    source: *const c_char,
    kind: *const c_char,
) -> bool {
    if url.is_null() || source.is_null() || kind.is_null() {
        return false;
    }
    let text = |ptr| unsafe { CStr::from_ptr(ptr) }.to_str();
    match (text(url), text(source), text(kind)) {
        (Ok(url), Ok(source), Ok(kind)) => blocks(url, source, kind),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{RULES, blocks};

    #[test]
    fn rules_are_aligned_for_use_in_place() {
        assert!(RULES.as_ptr().cast::<u64>().is_aligned());
    }

    #[test]
    fn distinguishes_same_origin_trackers_from_content() {
        let source = "http://127.0.0.1:8080";
        for (path, kind, expected) in [
            ("/adserver.js", "script", true),
            ("/analytics/analytics.js", "script", true),
            ("/analytics/collect?id=1", "xmlhttprequest", true),
            ("/tracker.gif?id=1", "image", true),
            ("/ads/banners/banner.png", "image", true),
            ("/app.js", "script", false),
            ("/photo", "image", false),
            ("/adserver.js", "document", false),
        ] {
            assert_eq!(
                blocks(&format!("{source}{path}"), source, kind),
                expected,
                "{kind} {path}"
            );
        }
        for host in [
            "js.datadome.co",
            "client.perimeterx.net",
            "a.px-cloud.net",
            "m.stripe.com",
            "cdn4.forter.com",
        ] {
            assert!(!blocks(&format!("https://{host}/"), source, "script"));
        }
        for url in [
            "https://collector-pxabc.px-client.net/api/v2/collector",
            "https://shop.example/akam/13/abc123",
        ] {
            assert!(!blocks(url, "https://shop.example/", "xmlhttprequest"));
        }
    }

    #[test]
    fn lets_through_bot_checks_served_by_the_site_itself() {
        for (site, path) in [
            ("https://www.walmart.com", "/px/PXu6b0qd2S/init.js"),
            ("https://www.samsclub.com", "/px/PXsLC3j22K/init.js"),
            ("https://www.bloomberg.com", "/8FCGYgk4/init.js"),
            (
                "https://www.fiverr.com",
                "/px/client/PXK3bezZfO/main.min.js",
            ),
            ("https://shop.example", "/px/client/main.min.js"),
        ] {
            assert!(
                !blocks(&format!("{site}{path}"), site, "script"),
                "{site}{path}"
            );
        }
        let source = "https://www.walmart.com/";
        assert!(blocks("https://beacon.walmart.com/a.gif", source, "image"));
        assert!(blocks(
            "https://www.google-analytics.com/analytics.js",
            source,
            "script"
        ));
    }
}
