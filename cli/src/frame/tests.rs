use std::rc::Rc;
use std::time::Duration;

use serde_json::json;

use crate::allow::Capability;
use crate::commands::{self, Context};
use crate::failure::Code;
use crate::held::Held;
use crate::launch::Options;
use crate::poll;
use crate::reference::{Ref, Tag};
use crate::snapshot::tests::{body, named, run, snapshot};
use crate::testing::{self, Session, options};

/// `/` is a shop on 127.0.0.1 with a form in a same-site iframe, which runs in the shop's
/// process, and one in a cross-site iframe on `localhost`, which runs in its own. `/nest/N`
/// holds a button and, down to level 4, an iframe on the other site.
fn pages(path: &str, port: u16) -> String {
    let button =
        |label: String| format!("<button onclick=\"this.textContent += ' done'\">{label}</button>");
    if let Some(who) = path.strip_prefix("/form?") {
        let script = format!("<script>window.who = '{who}'</script>");
        return format!(
            "{script}<label>{who} name <input></label>{}",
            button(format!("{who} send"))
        );
    }
    let Some(level) = path
        .strip_prefix("/nest/")
        .and_then(|level| level.parse::<u32>().ok())
    else {
        let far = format!("http://localhost:{port}/form?far");
        return format!(
            "<script>window.who = 'shop'</script><h1>Shop</h1><iframe id=near title=Near src=/form?near></iframe><iframe id=far title=Far src={far}></iframe>"
        );
    };
    let host = if level % 2 == 0 {
        "localhost"
    } else {
        "127.0.0.1"
    };
    let (width, height, next) = (1_000 - 100 * level, 700 - 100 * level, level + 1);
    let style = format!("width:{width}px;height:{height}px");
    let inner = format!(
        "<iframe title='level {next}' style='{style}' src=http://{host}:{port}/nest/{next}></iframe>"
    );
    button(format!("press {level}")) + if level < 4 { &inner } else { "" }
}

/// A session on the page at `path` of a new server, and the server's port.
fn open(path: &str) -> (Session, u16) {
    let session = Session::new();
    let port = testing::serve(pages);
    let url = format!("http://127.0.0.1:{port}{path}");
    let allowed = Options {
        allowed: vec![Capability::Eval],
        ..options()
    };
    commands::open(&session.context, &url, &allowed, Duration::ZERO).unwrap();
    (session, port)
}

#[test]
fn iframes_read_inline_and_their_refs_act_on_plain_and_held_connections() {
    let (session, _) = open("/");
    let targets = session
        .scope()
        .frame
        .connection
        .call("Target.getTargets", json!({}), None)
        .unwrap();
    let infos = targets["targetInfos"].as_array().unwrap();
    let apart: Vec<_> = infos
        .iter()
        .filter(|target| target["type"] == "iframe")
        .collect();
    assert!(
        apart.len() == 1 && apart[0]["url"].as_str().unwrap().contains("localhost"),
        "only the far iframe runs apart"
    );
    let before = snapshot(&session);
    let expected = [
        "# Shop",
        "@ref Iframe \"Near\"",
        "  @ref textbox \"near name\"",
        "  @ref button \"near send\"",
    ];
    let far = [
        "@ref Iframe \"Far\"",
        "  @ref textbox \"far name\"",
        "  @ref button \"far send\"",
    ];
    assert_eq!(
        body(&before),
        [expected.join("\n"), far.join("\n")].join("\n")
    );
    assert!(matches!(named(&before, "Far").document, Tag::Main(_)));
    assert!(matches!(named(&before, "far send").document, Tag::Frame(_)));

    let held = Context {
        held: Some(Rc::new(Held::default())),
        ..session.command()
    };
    for (context, text) in [
        (&session.context, "Ada"),
        (&held, "Grace"),
        (&held, "Hopper"),
    ] {
        for who in ["near", "far"] {
            let (field, send) = (
                named(&before, &format!("{who} name")),
                named(&before, &format!("{who} send")),
            );
            let (field, send, typed) =
                (field.to_string(), send.to_string(), format!("{text} {who}"));
            let ran = run(
                context,
                &[
                    &["fill", &field, &typed],
                    &["click", &send],
                    &["get", "value", &field],
                ],
            );
            assert!(ran.failure.is_none(), "{:?}", ran.failure);
            assert_eq!(ran.outputs[2].text, typed);
        }
    }
    let after = snapshot(&session).text;
    for who in ["near", "far"] {
        assert!(
            after.contains(&format!("textbox \"{who} name\" = \"Hopper {who}\"")),
            "{after}"
        );
        assert!(
            after.contains(&format!("button \"{who} send done done done\"")),
            "{after}"
        );
    }
}

#[test]
fn iframe_refs_respect_overlays_on_the_page_and_go_stale_when_the_iframe_navigates() {
    let (session, port) = open("/");
    let before = snapshot(&session);
    for (frame, who) in [("Near", "near"), ("Far", "far")] {
        let frame = named(&before, frame).to_string();
        let words: [&[&str]; 4] = [
            &["frame", &frame],
            &["eval", "window.who"],
            &["frame", "main"],
            &["eval", "window.who"],
        ];
        let ran = run(&session.context, &words);
        assert!(ran.failure.is_none(), "{:?}", ran.failure);
        assert_eq!(
            (ran.outputs[1].text.as_str(), ran.outputs[3].text.as_str()),
            (who, "shop")
        );
    }
    let act = |words: &[&str], name: &str| {
        let target = named(&before, name).to_string();
        run(&session.context, &[&[words, &[target.as_str()]].concat()]).failure
    };
    session.eval("document.body.insertAdjacentHTML('beforeend', '<div id=veil style=\"position:fixed;inset:0\"></div>')");
    for who in ["near", "far"] {
        let covered = act(&["click"], &format!("{who} send")).unwrap();
        assert!(
            covered.code == Code::Covered
                && covered.message.ends_with("is covered by <div id=\"veil\">"),
            "{covered}"
        );
    }
    session.eval(&format!(
        "document.querySelector('#veil').remove(); document.querySelector('#near').src = '/form?again';
         document.querySelector('#far').src = 'http://localhost:{port}/form?again'"
    ));
    let again = || (snapshot(&session).text.matches("again send").count() == 2).then_some(());
    assert!(
        poll::until(Duration::from_secs(5), Duration::from_millis(100), again).is_some(),
        "both iframes load again"
    );
    for who in ["near", "far"] {
        let stale = act(&["click"], &format!("{who} send")).unwrap();
        assert!(
            stale.code == Code::StaleRef && stale.message.ends_with("is from an earlier page"),
            "{stale}"
        );
    }
    assert!(act(&["frame"], "Far").is_none());
}

#[test]
fn snapshots_read_three_iframes_deep_and_act_through_every_process() {
    let (session, _) = open("/nest/0");
    let nested = snapshot(&session);
    let expected = [
        "@ref button \"press 0\"",
        "@ref Iframe \"level 1\"",
        "  @ref button \"press 1\"",
        "  @ref Iframe \"level 2\"",
        "    @ref button \"press 2\"",
        "    @ref Iframe \"level 3\"",
        "      @ref button \"press 3\"",
        "      @ref Iframe \"level 4\"",
    ];
    assert_eq!(body(&nested), expected.join("\n"));
    let act = |words: &[&str], reference: Ref| {
        run(
            &session.context,
            &[&[words, &[reference.to_string().as_str()]].concat()],
        )
    };
    assert!(act(&["click"], named(&nested, "press 3")).failure.is_none());
    assert!(snapshot(&session).text.contains("button \"press 3 done\""));
    assert!(act(&["frame"], named(&nested, "level 4")).failure.is_none());
    let deepest = snapshot(&session);
    assert_eq!(body(&deepest), "@ref button \"press 4\"");
    assert!(
        act(&["click"], named(&deepest, "press 4"))
            .failure
            .is_none()
    );
    assert!(snapshot(&session).text.contains("press 4 done"));
}
