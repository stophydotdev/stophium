use adblock::Engine;
use adblock::request::Request;
use std::ffi::{CStr, c_char};
use std::sync::LazyLock;

static ENGINE: LazyLock<Engine> = LazyLock::new(|| {
    let mut engine = Engine::default();
    engine
        .deserialize(include_bytes!(concat!(env!("OUT_DIR"), "/rules.bin")))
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
    use super::blocks;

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
    }

    #[test]
    fn allows_antibot_challenge_scripts() {
        let source = "https://example.com";
        for url in [
            "https://challenges.cloudflare.com/turnstile/v0/api.js",
            "https://example.com/cdn-cgi/challenge-platform/h/b/orchestrate/chl_page/v1",
            "https://js.datadome.co/tags.js",
            "https://geo.captcha-delivery.com/captcha/?initialCid=1",
            "https://client.px-cdn.net/PX123/main.min.js",
            "https://js.hcaptcha.com/1/api.js",
            "https://www.recaptcha.net/recaptcha/api.js",
            "https://client-api.arkoselabs.com/v2/api.js",
        ] {
            assert!(!blocks(url, source, "script"), "blocked {url}");
        }
    }
}
