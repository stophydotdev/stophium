use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cli::allow::Capability;
use crate::cli::commands::Context;
use crate::cli::held::Held;
use crate::cli::testing::{self, Session, run};
use crate::failure::Code;
use crate::poll;

/// A session on the test site that allows `eval`, and `files` for screenshots.
fn session() -> Session {
    let url = format!("http://127.0.0.1:{}/", testing::site());
    Session::allowing(&[Capability::Eval, Capability::Files], &url)
}

/// The value of `script`, run by `eval` as one command, with the session's overrides applied.
fn eval(context: &Context, script: &str) -> Value {
    run(context, &["eval", script]).unwrap().json["value"].clone()
}

#[test]
fn overrides_hold_while_commands_run_and_the_user_agent_keeps_to_the_engine() {
    let session = session();
    let context = &session.context;
    let set = |words: &[&str]| run(context, &[&["set"], words].concat());
    let window = session.eval("innerWidth");
    set(&["viewport", "500", "400", "2"]).unwrap();
    let viewport = eval(context, "[innerWidth, innerHeight, devicePixelRatio]");
    assert_eq!(viewport, json!([500, 400, 2]));
    let wait_for_window = || {
        let resized = || (session.eval("innerWidth") == window).then_some(());
        let resized = poll::until(Duration::from_secs(2), Duration::from_millis(20), resized);
        assert!(
            resized.is_some(),
            "the page did not return to its original width"
        );
    };
    wait_for_window();

    let refused = set(&["device", "iPhone 15"]).unwrap_err();
    assert_eq!(refused.code, Code::Usage);
    assert!(refused.message.contains("runs Safari"), "{refused}");
    let brands = "navigator.userAgentData.brands.map(b => b.brand + ' ' + b.version).join()";
    let own = session.eval(&format!(
        "[{brands}, navigator.userAgent.match(/Chrome.(\\d+)/)[1]]"
    ));
    set(&["device", "pixel 9"]).unwrap();
    let phone = eval(
        context,
        &format!(
            "[screen.width, screen.height, devicePixelRatio, navigator.maxTouchPoints,
              navigator.userAgent, navigator.platform, navigator.userAgentData.platform,
              navigator.userAgentData.mobile, {brands}]"
        ),
    );
    let agent = format!(
        "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{}.0.0.0 \
         Mobile Safari/537.36",
        own[1].as_str().unwrap()
    );
    let android = ["Linux armv81", "Android"];
    let expected = json!([
        412, 923, 2.625, 5, agent, android[0], android[1], true, own[0]
    ]);
    assert_eq!(phone, expected, "the browser's own brands and version");

    let media =
        "[matchMedia('(prefers-color-scheme: light)').matches, matchMedia('print').matches]";
    let plain = session.eval(media);
    set(&["media", "light", "print"]).unwrap();
    assert_eq!(eval(context, media), json!([true, true]));
    set(&["offline"]).unwrap();
    assert_eq!(eval(context, "navigator.onLine"), false);
    set(&["offline", "off"]).unwrap();
    set(&["headers", "x-one:1", "x-two: 2"]).unwrap();
    let echoed = "fetch('/headers').then(r => r.json()).then(h => [h['x-one'], h['x-two']])";
    assert_eq!(eval(context, echoed), json!(["1", "2"]));
    set(&["geo", "37.5", "-122.25"]).unwrap();
    let located = "new Promise(done => navigator.geolocation.getCurrentPosition(
        at => done([at.coords.latitude, at.coords.longitude]), failed => done(failed.message)))";
    assert_eq!(eval(context, located), json!([37.5, -122.25]));

    set(&["clear"]).unwrap();
    wait_for_window();
    let cleared = format!("[innerWidth === {window}, navigator.onLine, {media}]");
    assert_eq!(eval(context, &cleared), json!([true, true, plain]));
}

#[test]
fn a_held_connection_keeps_overrides_between_commands_and_takes_new_ones() {
    let session = session();
    let held = Rc::new(Held::default());
    let kept = Context {
        held: Some(Rc::clone(&held)),
        ..session.command()
    };
    run(&kept, &["set", "viewport", "600", "500"]).unwrap();
    assert_eq!(eval(&kept, "innerWidth"), 600);
    assert_eq!(session.eval("innerWidth"), 600, "kept between commands");
    run(&kept, &["set", "viewport", "700", "500"]).unwrap();
    assert_eq!(eval(&kept, "innerWidth"), 700);
}

#[test]
fn highlight_outlines_an_element_in_later_screenshots_without_touching_the_page() {
    let session = session();
    let context = &session.context;
    let button = "document.body.innerHTML = `<button id=b style='position:absolute;left:100px;
        top:100px;width:100px;height:40px'>b</button>`; document.styleSheets.length";
    assert_eq!(eval(context, button), 0);
    let shot = session.dir.join("shot.png");
    let edge = || {
        run(context, &["screenshot", shot.to_str().unwrap()]).unwrap();
        let png = std::fs::read(&shot).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        let width = usize::try_from(frame.width).unwrap();
        let at = (100 * width + 150) * frame.color_type.samples();
        pixels[at..at + 3].to_vec()
    };
    let plain = edge();
    let shown = run(context, &["highlight", "#b"]).unwrap();
    assert_eq!(shown.json["highlight"], "#b");
    assert_eq!(edge(), [255, 0, 0], "a red outline on the border");
    let styles = "[document.styleSheets.length, document.querySelectorAll('style').length]";
    assert_eq!(eval(context, styles), json!([0, 0]));
    run(context, &["highlight"]).unwrap();
    assert_eq!(edge(), plain);
}
