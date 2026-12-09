use std::path::PathBuf;

use serde_json::json;

use super::find::By;
use super::{ActCommand, FindAction, run};
use crate::batch::Line;
use crate::failure::Code;
use crate::testing::Session;

/// Logs events to `<html data-log>`, which the tests read from their isolated world.
const LOG: &str = "<script>const root = document.documentElement; root.dataset.log = '';
  for (const type of ['mousemove', 'click', 'keydown', 'input', 'change']) addEventListener(type,
    (event) => { root.dataset.log += ` ${type}:${event.isTrusted}:${event.key ?? ''}`; }, true);</script>";

/// Whether the page logged `entry`, such as `click:true:`.
fn logged(session: &Session, entry: &str) -> bool {
    session.eval(&format!(
        "document.documentElement.dataset.log.split(' ').includes('{entry}')"
    )) == true
}

fn act(session: &Session, command: ActCommand) -> crate::commands::Output {
    run(&session.context, command).unwrap()
}

fn target(text: &str) -> String {
    text.to_owned()
}

#[test]
fn clicks_are_trusted_and_the_mouse_travels_a_curve() {
    let session = Session::open(&format!(
        "{LOG}<div style=height:2500px></div><button onclick='this.textContent = scrollY > 0'>go</button>"
    ));
    let clicked = act(
        &session,
        ActCommand::Click {
            target: target("button"),
        },
    );
    assert_eq!(clicked.text, "clicked button");
    assert_eq!(
        session.eval("document.querySelector('button').textContent"),
        "true"
    );
    let moves =
        session.eval("document.documentElement.dataset.log.split(' mousemove:true:').length - 1");
    assert!(moves.as_u64() > Some(5), "{moves} moves");
    assert!(logged(&session, "click:true:"));
    let mouse = session
        .context
        .store
        .load("test")
        .unwrap()
        .unwrap()
        .carried
        .mouse;
    assert!(
        mouse.is_some(),
        "the mouse position is kept for the next command"
    );

    let before = session.eval("scrollY").as_f64().unwrap();
    assert!(
        before > 1_000.0,
        "the click scrolled the button into view: {before}"
    );
    let up = Line::parse(&["scroll", "up", "600"].map(str::to_owned)).unwrap();
    crate::session_command(up.command, &session.context).unwrap();
    let scrolled = (0..40).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        session.eval("scrollY").as_f64() < Some(before - 500.0)
    });
    assert!(scrolled, "the wheel scrolls the page back up");
}

#[test]
fn fields_take_text_and_keys() {
    let session = Session::open(&format!(
        "{LOG}<input id=name value=old><textarea id=notes></textarea>\
         <input id=decoy onfocus=\"document.querySelector('#next').focus()\"><input id=next>"
    ));
    let value =
        |selector: &str| session.eval(&format!("document.querySelector('{selector}').value"));
    let fill = ActCommand::Fill {
        target: target("#name"),
        text: "Ada".to_owned(),
    };
    act(&session, fill);
    assert_eq!(value("#name"), "Ada");
    act(
        &session,
        ActCommand::Type {
            target: target("#notes"),
            text: "Hi!".to_owned(),
        },
    );
    act(
        &session,
        ActCommand::Press {
            key: "Enter".to_owned(),
        },
    );
    assert_eq!(value("#notes"), "Hi!\n");
    assert!(logged(&session, "keydown:true:!") && logged(&session, "keydown:true:Enter"));
    let decoy = ActCommand::Fill {
        target: target("#decoy"),
        text: "x".to_owned(),
    };
    let stolen = run(&session.context, decoy).unwrap_err();
    assert_eq!(stolen.code, Code::Covered, "{stolen}");
    assert_eq!(
        value("#next"),
        "",
        "text never goes into the field that took the focus"
    );
}

#[test]
fn check_ticks_once() {
    let session = Session::open("<input type=checkbox id=agree><button id=plain>plain</button>");
    let check = || {
        act(
            &session,
            ActCommand::Check {
                target: target("#agree"),
            },
        )
    };
    assert_eq!(check().json["changed"], true);
    assert_eq!(check().json["changed"], false);
    assert_eq!(
        session.eval("document.querySelector('#agree').checked"),
        true
    );
    let plain = run(
        &session.context,
        ActCommand::Check {
            target: target("#plain"),
        },
    );
    assert_eq!(plain.unwrap_err().code, Code::NotEditable);
}

#[test]
fn blocked_actions_name_what_blocks_them() {
    let session = Session::open(
        "<button id=under>under</button><button id=off disabled>off</button>\
         <button id=gone style=display:none>gone</button><input type=checkbox id=box>\
         <div id=cover class=modal style='position:fixed;left:0;top:0;width:60px;height:40px'></div>\
         <p style=margin-top:200px><button id=menu onmouseenter=\"tip.hidden = false\">menu</button></p>\
         <div id=tip hidden style='position:fixed;inset:0'></div>",
    );
    let failure = |command| run(&session.context, command).unwrap_err();
    let covered = failure(ActCommand::Click {
        target: target("#under"),
    });
    assert_eq!(covered.code, Code::Covered);
    assert_eq!(
        covered.message,
        r#"#under is covered by <div id="cover" class="modal">"#
    );
    assert_eq!(
        failure(ActCommand::Click {
            target: target("#off")
        })
        .code,
        Code::Disabled
    );
    assert_eq!(
        failure(ActCommand::Hover {
            target: target("#gone")
        })
        .code,
        Code::Hidden
    );
    let hovered = failure(ActCommand::Click {
        target: target("#menu"),
    });
    assert_eq!(
        hovered.message, r#"#menu is covered by <div id="tip">"#,
        "what the hover opened stops the press"
    );
    let not_text = failure(ActCommand::Fill {
        target: target("#box"),
        text: "x".to_owned(),
    });
    assert_eq!(not_text.code, Code::NotEditable);
    assert_eq!(
        session.eval("document.querySelector('#under').textContent"),
        "under"
    );
}

#[test]
fn selects_choose_options_and_uploads_skip_the_picker() {
    let session = Session::open(&format!(
        "{LOG}<select id=size><option value=s>Small<option value=l>Large</select>\
         <input type=file id=file>"
    ));
    let large = vec!["Large".to_owned()];
    let chosen = act(
        &session,
        ActCommand::Select {
            target: target("#size"),
            values: large,
        },
    );
    assert_eq!(chosen.json["chosen"], json!(["Large"]));
    assert_eq!(session.eval("document.querySelector('#size').value"), "l");
    assert!(
        logged(&session, "change:true:"),
        "the arrow keys fire a trusted change"
    );

    let file = std::env::temp_dir().join(format!("stophium-upload-{}.txt", std::process::id()));
    std::fs::write(&file, "hello").unwrap();
    act(
        &session,
        ActCommand::Upload {
            target: target("#file"),
            paths: vec![file.clone()],
        },
    );
    assert_eq!(
        session.eval("document.querySelector('#file').files[0].size"),
        5
    );
    std::fs::remove_file(file).ok();
    let nowhere = vec![PathBuf::from("/nonexistent")];
    let missing = run(
        &session.context,
        ActCommand::Upload {
            target: target("#file"),
            paths: nowhere,
        },
    );
    assert_eq!(missing.unwrap_err().code, Code::Io);
}

#[test]
fn find_acts_on_what_a_person_would_name() {
    let session = Session::open(
        "<label>Email <input id=email></label><input id=search placeholder='Search docs'>\
         <button onclick=\"this.textContent = 'sent'\">Send it</button><p>Read <a href=/more onclick='event.preventDefault(); this.id = \"opened\"'>more</a></p>",
    );
    let find = |by, value: &str, action, text: Option<&str>, name: Option<&str>| {
        run(
            &session.context,
            ActCommand::Find {
                by,
                value: value.to_owned(),
                action,
                text: text.map(str::to_owned),
                name: name.map(str::to_owned),
            },
        )
    };
    find(By::Label, "email", FindAction::Fill, Some("a@b.c"), None).unwrap();
    find(
        By::Placeholder,
        "search",
        FindAction::Type,
        Some("rust"),
        None,
    )
    .unwrap();
    let sent = find(By::Role, "button", FindAction::Click, None, Some("send")).unwrap();
    assert!(
        sent.json["ref"].as_str().unwrap().starts_with("@e"),
        "{}",
        sent.json
    );
    assert_eq!(sent.json["matches"], 1);
    assert_eq!(
        session.eval("[...document.querySelectorAll('input, button')].map((field) => field.value || field.textContent)"),
        json!(["a@b.c", "rust", "sent"])
    );
    find(By::Text, "more", FindAction::Click, None, None).unwrap();
    assert_eq!(session.eval("document.querySelector('a').id"), "opened");
    let none = find(By::Role, "button", FindAction::Click, None, Some("cancel")).unwrap_err();
    assert_eq!(none.code, Code::NotFound);
}
