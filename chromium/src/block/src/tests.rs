use std::ffi::CString;
use std::fs;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;

use crate::{blocks, open, request, stophium_block_matches, stophium_block_open};

#[test]
#[expect(unsafe_code, reason = "the test calls in as the browser does")]
fn each_engine_gives_its_own_answer_to_a_request_asked_again() {
    let compiled = |rules: &str, name: &str| {
        let path = std::env::temp_dir().join(format!("stophium-{name}-{}", std::process::id()));
        let mut set = FilterSet::new(false);
        set.add_filter_list(rules.to_owned(), ParseOptions::default());
        fs::write(&path, Engine::new_with_filter_set(set).serialize()).expect("write");
        let path = CString::new(path.to_string_lossy().into_owned()).expect("a path");
        let engine = unsafe { stophium_block_open(path.as_ptr()) };
        fs::remove_file(path.to_string_lossy().as_ref()).ok();
        engine
    };
    let (ads, none) = (
        compiled("||ads.example^", "ads"),
        compiled("||x.example^", "none"),
    );
    let text = |text: &str| CString::new(text).expect("no NUL");
    let long = format!("https://ads.example/{}", "a".repeat(3000));
    let page = text("https://news.example/");
    for url in [
        "https://ads.example/a.js",
        "https://ads.example/b.js",
        &long,
    ] {
        let (url, kind) = (text(url), text("script"));
        let asks = [ads, none, ads, none, none, ads];
        let answers = asks.map(|engine| unsafe {
            stophium_block_matches(engine, url.as_ptr(), page.as_ptr(), kind.as_ptr())
        });
        assert_eq!(answers, [true, false, true, false, false, true]);
        let image = text("image");
        let other_kind = asks.map(|engine| unsafe {
            stophium_block_matches(engine, url.as_ptr(), page.as_ptr(), image.as_ptr())
        });
        assert_eq!(other_kind, answers);
    }
}

#[test]
fn a_request_reads_as_request_new_reads_it_whatever_source_came_before() {
    let read = |request: &Request| {
        let Request {
            request_type,
            is_http,
            is_https,
            is_supported,
            is_third_party,
            url,
            hostname,
            hostname_hashes,
            source_hostname_hashes,
            ..
        } = request;
        format!(
            "{request_type:?} {is_http} {is_https} {is_supported} {is_third_party} {url} \
             {hostname} {hostname_hashes:?} {source_hostname_hashes:?} {:?}",
            request.get_tokens()
        )
    };
    let urls = [
        "https://Ads.Example.com:8443/A.js?x=1#f",
        "http://127.0.0.1:8080/pixel.gif",
        "https://[::1]/x",
        "wss://socket.example/feed",
        "https://bücher.example/b",
        "https://cdn.news.co.uk/app.js",
        "blob:https://x.example/0b1c",
        "data:text/plain,hi",
        "//no-scheme.example/x",
        "no-scheme.example:8080/x",
    ];
    let sources = [
        "https://news.example/",
        "https://sub.news.co.uk/",
        "https://news.example/",
        "",
        "null",
        "file:///tmp/page.html",
        "https://cdn.news.co.uk/",
    ];
    let asks = sources
        .iter()
        .flat_map(|source| urls.map(|url| (url, *source)));
    for (url, source) in asks {
        let expected = Request::new(url, source, "script", "GET").ok();
        let built = request(url, source, "script");
        let (built, expected) = (built.as_ref().map(read), expected.as_ref().map(read));
        assert_eq!(built, expected, "{url} from {source}");
    }
}

#[test]
fn an_engine_file_blocks_by_rule_and_by_resource_type_and_nothing_else_opens() {
    let path = std::env::temp_dir().join(format!("stophium-block-{}", std::process::id()));
    let mut set = FilterSet::new(false);
    let rules = "||ads.example^\n*$image,third-party".to_owned();
    set.add_filter_list(rules, ParseOptions::default());
    fs::write(&path, Engine::new_with_filter_set(set).serialize()).expect("write the engine");
    let engine = open(&path).expect("the engine opens");
    let page = "https://news.example/story";
    assert!(blocks(&engine, "https://ads.example/a.js", page, "script"));
    assert!(blocks(&engine, "https://cdn.other/cat.png", page, "image"));
    assert!(!blocks(&engine, "https://cdn.other/app.js", page, "script"));
    assert!(!blocks(
        &engine,
        "https://news.example/logo.png",
        page,
        "image"
    ));

    fs::write(&path, b"not an engine").expect("write the file");
    assert!(open(&path).is_none());
    fs::remove_file(&path).ok();
    assert!(open(&path).is_none());
}
