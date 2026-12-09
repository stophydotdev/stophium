use std::rc::Rc;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::act::{self, ActCommand};
use crate::batch;
use crate::commands::{self, Context, Output};
use crate::failure::{Code, Result};
use crate::flow::{self, FlowCommand};
use crate::held::Held;
use crate::reference::{Ref, Tag};
use crate::snapshot::{self, Options, Rendered};
use crate::testing::{self, Session, options};

/// `/` is a shop on 127.0.0.1 with a form in a same-site iframe, which runs in the shop's
/// process, and one in a cross-site iframe on `localhost`, which runs in its own. `/nest/N`
/// holds a button and, down to level 4, an iframe on the other site.
fn pages(path: &str, port: u16) -> String {
    if let Some(who) = path.strip_prefix("/form?") {
        return format!(
            "<label>{who} name <input></label>\
             <button onclick=\"this.textContent = '{who} sent'\">{who} send</button>"
        );
    }
    let Some(level) = path
        .strip_prefix("/nest/")
        .and_then(|level| level.parse::<u32>().ok())
    else {
        return format!(
            "<h1>Shop</h1><iframe id=near title=Near src=/form?near></iframe>\
             <iframe id=far title=Far src=http://localhost:{port}/form?far></iframe>"
        );
    };
    let button = format!(
        "<button onclick=\"this.textContent = 'press {level} done'\">press {level}</button>"
    );
    if level == 4 {
        return button;
    }
    let host = if level % 2 == 0 {
        "localhost"
    } else {
        "127.0.0.1"
    };
    let (width, height) = (1_000 - 100 * level, 700 - 100 * level);
    format!(
        "{button}<iframe title='level {}' style='width:{width}px;height:{height}px' \
         src=http://{host}:{port}/nest/{}></iframe>",
        level + 1,
        level + 1
    )
}

/// A session on the page at `path` of a new server, and the server's port.
fn open(path: &str) -> (Session, u16) {
    let session = Session::open("");
    let port = testing::serve(pages);
    let url = format!("http://127.0.0.1:{port}{path}");
    commands::open(&session.context, &url, &options(), Duration::ZERO).unwrap();
    (session, port)
}

fn snapshot(session: &Session) -> Rendered {
    snapshot::take(&mut session.scope().frame, Options::default()).unwrap()
}

/// The snapshot's lines below the page line, with every ref written `@ref`.
fn hidden(snapshot: &Rendered) -> String {
    fn hide(word: &str) -> &str {
        if word.parse::<Ref>().is_ok() {
            "@ref"
        } else {
            word
        }
    }
    let lines: Vec<String> = snapshot
        .text
        .lines()
        .skip(1)
        .map(|line| line.split(' ').map(hide).collect::<Vec<_>>().join(" "))
        .collect();
    lines.join("\n")
}

fn named(snapshot: &Rendered, name: &str) -> Ref {
    let found = snapshot.refs.iter().find(|labelled| labelled.name == name);
    found.map_or_else(
        || panic!("no ref named {name} in\n{}", snapshot.text),
        |labelled| labelled.reference,
    )
}

fn click(session: &Session, reference: Ref) -> Result<Output> {
    let target = reference.to_string();
    act::run(&session.context, ActCommand::Click { target })
}

fn frame(session: &Session, reference: Ref) {
    let target = reference.to_string();
    flow::run(&session.context, FlowCommand::Frame { target }).unwrap();
}

#[test]
fn iframes_read_inline_and_their_refs_act_without_choosing_the_frame() {
    let (session, _) = open("/");
    let targets = session
        .scope()
        .frame
        .connection
        .call("Target.getTargets", json!({}), None)
        .unwrap();
    let processes: Vec<&Value> = targets["targetInfos"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|target| target["type"] == "iframe")
        .map(|target| &target["url"])
        .collect();
    assert_eq!(processes.len(), 1, "only the far iframe runs apart");
    assert!(processes[0].as_str().unwrap().contains("localhost"));

    let before = snapshot(&session);
    assert_eq!(
        hidden(&before),
        [
            "# Shop",
            "@ref Iframe \"Near\"",
            "  @ref textbox \"near name\"",
            "  @ref button \"near send\"",
            "@ref Iframe \"Far\"",
            "  @ref textbox \"far name\"",
            "  @ref button \"far send\"",
        ]
        .join("\n")
    );
    assert!(matches!(named(&before, "Far").document, Tag::Main(_)));
    assert!(matches!(named(&before, "far send").document, Tag::Frame(_)));
    for who in ["near", "far"] {
        let fill = ActCommand::Fill {
            target: named(&before, &format!("{who} name")).to_string(),
            text: format!("Ada {who}"),
        };
        act::run(&session.context, fill).unwrap();
        click(&session, named(&before, &format!("{who} send"))).unwrap();
    }
    let after = snapshot(&session).text;
    for who in ["near", "far"] {
        let filled = format!("textbox \"{who} name\" = \"Ada {who}\"");
        assert!(after.contains(&filled), "{after}");
        assert!(after.contains(&format!("button \"{who} sent\"")), "{after}");
    }
}

#[test]
fn a_held_connection_acts_in_both_iframes_and_reuses_their_worlds() {
    let (session, _) = open("/");
    let refs = snapshot(&session);
    let context = Context {
        store: session.context.store.clone(),
        session: session.context.session.clone(),
        within: None,
        tab: None,
        held: Some(Rc::new(Held::default())),
        capture: Vec::new(),
        budget: Rc::default(),
    };
    let line = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
    let target = |name: &str| named(&refs, name).to_string();
    let mut commands: Vec<Vec<String>> = Vec::new();
    for who in ["near", "far"] {
        let text = format!("Ada {who}");
        commands.push(line(&["fill", &target(&format!("{who} name")), &text]));
        commands.push(line(&["click", &target(&format!("{who} send"))]));
    }
    commands.push(line(&["snapshot"]));
    let ran = batch::run(&context, batch::parse(&commands).unwrap());
    assert!(ran.failure.is_none(), "{:?}", ran.failure);
    let after = &ran.outputs[4].text;
    for who in ["near", "far"] {
        let filled = format!("textbox \"{who} name\" = \"Ada {who}\"");
        assert!(after.contains(&filled), "{after}");
        assert!(after.contains(&format!("button \"{who} sent\"")), "{after}");
    }

    let far = target("far name");
    let again = [
        line(&["fill", &far, "Grace far"]),
        line(&["get", "value", &far]),
    ];
    let reused = batch::run(&context, batch::parse(&again).unwrap());
    assert!(reused.failure.is_none(), "{:?}", reused.failure);
    assert_eq!(reused.outputs[1].text, "Grace far");
}

#[test]
fn iframe_refs_respect_overlays_on_the_page_and_go_stale_when_the_iframe_navigates() {
    let (session, port) = open("/");
    let before = snapshot(&session);
    session.eval(
        "document.body.insertAdjacentHTML('beforeend', '<div id=veil style=\"position:fixed;inset:0\"></div>')",
    );
    for who in ["near", "far"] {
        let covered = click(&session, named(&before, &format!("{who} send"))).unwrap_err();
        assert_eq!(covered.code, Code::Covered, "{covered}");
        assert!(
            covered.message.ends_with("is covered by <div id=\"veil\">"),
            "{covered}"
        );
    }
    session.eval(&format!(
        "document.querySelector('#veil').remove();
         document.querySelector('#near').src = '/form?again';
         document.querySelector('#far').src = 'http://localhost:{port}/form?again'"
    ));
    let navigated = (0..50).any(|_| {
        thread::sleep(Duration::from_millis(100));
        snapshot(&session).text.matches("again send").count() == 2
    });
    assert!(navigated, "both iframes load their new documents");
    for who in ["near", "far"] {
        let stale = click(&session, named(&before, &format!("{who} send"))).unwrap_err();
        assert_eq!(stale.code, Code::StaleRef, "{stale}");
        assert!(
            stale.message.ends_with("is from an earlier page"),
            "{stale}"
        );
    }
    frame(&session, named(&before, "Far"));
}

#[test]
fn snapshots_read_three_iframes_deep_and_act_through_every_process() {
    let (session, _) = open("/nest/0");
    let nested = snapshot(&session);
    assert_eq!(
        hidden(&nested),
        [
            "@ref button \"press 0\"",
            "@ref Iframe \"level 1\"",
            "  @ref button \"press 1\"",
            "  @ref Iframe \"level 2\"",
            "    @ref button \"press 2\"",
            "    @ref Iframe \"level 3\"",
            "      @ref button \"press 3\"",
            "      @ref Iframe \"level 4\"",
        ]
        .join("\n")
    );
    click(&session, named(&nested, "press 3")).unwrap();
    assert!(snapshot(&session).text.contains("button \"press 3 done\""));

    frame(&session, named(&nested, "level 4"));
    let deepest = snapshot(&session);
    assert_eq!(hidden(&deepest), "@ref button \"press 4\"");
    click(&session, named(&deepest, "press 4")).unwrap();
    assert!(snapshot(&session).text.contains("press 4 done"));
}
