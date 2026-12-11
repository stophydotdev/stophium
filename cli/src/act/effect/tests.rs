use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::commands;
use crate::failure::{Code, Ran};
use crate::testing::{self, Session, options, run};

/// A page whose controls each do one kind of thing, and the pages its links lead to.
fn pages(path: &str, _: u16) -> String {
    match path {
        "/next" | "/next?" => "<title>Next</title><p>the next page</p>".to_owned(),
        "/slow" => {
            thread::sleep(Duration::from_millis(300));
            "slow".to_owned()
        }
        "/later" => "<script src=/slow></script><title>Later</title>".to_owned(),
        "/fastly" => "<title>Client Challenge</title>\
                      <link href=/_fs-ch-1T1wmsGaOgGaSxcX/assets/styles.css rel=stylesheet>"
            .to_owned(),
        _ => HOME.to_owned(),
    }
}

const HOME: &str = "<title>Home</title>
<style>#menu { position: relative } #menu ul { display: none; position: absolute; margin: 0 }
  #menu:hover ul { display: block }</style>
<button id=change onclick=\"out.textContent = 'changed'\">change</button>
<button id=nothing>nothing</button>
<button id=later onclick=\"requestAnimationFrame(() => setTimeout(() => out.textContent = 'later'))\">later</button>
<button id=fetch onclick=\"fetch('/slow').then(() => out.textContent = 'fetched')\">fetch</button>
<form action=/next><button id=submit>submit</button></form>
<p id=out></p>
<div id=menu><span>Account</span><ul><li><a href=#billing>Billing</a></ul></div>
<input id=search oninput=\"clearTimeout(this.timer); this.timer = setTimeout(() => hints.textContent = 'hints for ' + this.value, 300)\">
<p id=hints></p>
<promo-box></promo-box>
<a id=part href=#part>part</a> <a id=next href=/next>next</a> <a id=tab href=/later target=_blank>tab</a> <a id=challenge href=/fastly>challenge</a>
<script>customElements.define('promo-box', class extends HTMLElement {
  constructor() {
    super();
    const root = this.attachShadow({mode: 'closed'});
    root.innerHTML = '<button>Apply</button><p></p>';
    root.querySelector('button').onclick = () => root.querySelector('p').textContent = 'applied';
  }
});</script>";

#[test]
fn an_action_says_what_it_did_to_the_page_once_the_page_settles() {
    let session = Session::new();
    let port = testing::serve(pages);
    let home = format!("http://127.0.0.1:{port}/");
    let open = || commands::open(&session.context, &home, &options(), Duration::ZERO).unwrap();
    open();
    let said = |words: &[&str]| run(&session.context, words).unwrap();
    let effect = |words: &[&str]| said(words).json["effect"]["page"].clone();
    let read = |target: &str| said(&["get", "text", target]).text;

    assert_eq!(
        said(&["click", "#change"]).text,
        "the page changed: \"changed\""
    );
    assert_eq!(said(&["click", "#nothing"]).text, "no visible change");
    assert_eq!(
        said(&["focus", "#nothing"]).text,
        "ok",
        "focus need not show"
    );
    assert_eq!(effect(&["click", "#later"]), "changed", "in the next frame");
    assert_eq!(
        said(&["click", "#fetch"]).text,
        "the page changed: \"fetched\"",
        "once the request it started ended"
    );
    assert_eq!(
        effect(&["hover", "#menu span"]),
        "changed",
        "CSS shows the menu"
    );
    let typed = said(&["fill", "#search", "abc"]).text;
    assert_eq!(typed, "the page changed: \"hints for abc\"");
    assert_eq!(read("#hints"), "hints for abc", "the fill waited for them");

    let snapshot = said(&["snapshot", "-i"]).text;
    let apply = snapshot.lines().find(|line| line.ends_with("button Apply"));
    let apply = apply.and_then(|line| line.split(' ').next()).unwrap();
    assert_eq!(
        effect(&["click", apply]),
        "changed",
        "in a closed shadow root"
    );

    let went = said(&["click", "#part"]);
    assert_eq!(went.json["effect"]["url"], format!("{home}#part"));
    let next = said(&["click", "#next"]);
    assert_eq!(
        next.text,
        format!("navigated to \"Next\" http://127.0.0.1:{port}/next")
    );

    open();
    let submitted = said(&["click", "#submit"]).json;
    assert_eq!(submitted["effect"]["page"], "navigated", "{submitted}");

    open();
    let tab = said(&["click", "#tab"]);
    assert_eq!(tab.json["effect"]["page"], "opened", "{}", tab.text);
    assert!(tab.text.starts_with("opened tab "), "{}", tab.text);
    assert_eq!(
        tab.json["effect"]["settled"], true,
        "the hidden opener held still"
    );
    assert_eq!(
        said(&["get", "title"]).text,
        "Later",
        "commands use the new tab, once it loaded"
    );

    open();
    let challenged = run(&session.context, &["click", "#challenge"]).unwrap_err();
    assert_eq!(
        (challenged.code, challenged.ran),
        (Code::Challenged, Ran::Yes)
    );
    let vendor = &challenged.json()["error"]["challenge"]["vendor"];
    assert_eq!(vendor, &Value::from("fastly"));
}

/// A page whose button shows a line at once and then waits on a request that takes longer
/// than settling waits.
fn long(path: &str, _: u16) -> String {
    if path == "/long" {
        thread::sleep(Duration::from_secs(7));
    }
    "<p id=out></p><button onclick=\"out.textContent = 'building the report'; fetch('/long')\">\
     go</button>"
        .to_owned()
}

#[test]
fn a_long_request_leaves_what_the_page_showed_meanwhile() {
    let session = Session::new();
    let port = testing::serve(long);
    let home = format!("http://127.0.0.1:{port}/");
    commands::open(&session.context, &home, &options(), Duration::ZERO).unwrap();
    let went = run(&session.context, &["click", "button"]).unwrap();
    let effect = &went.json["effect"];
    assert_eq!(
        (&effect["settled"], &effect["shown"]),
        (&false.into(), &"building the report".into()),
        "{}",
        went.text
    );
}

#[test]
fn a_button_in_a_frame_that_changes_the_page_around_it_changed_the_page() {
    let session = Session::open(
        "<p id=out></p><iframe srcdoc=\"<button onclick=&quot;parent.out.textContent = \
         'told'&quot;>Tell</button>\"></iframe>",
    );
    let snapshot = run(&session.context, &["snapshot", "-i"]).unwrap().text;
    let tell = snapshot.lines().find(|line| line.ends_with("button Tell"));
    let tell = tell.and_then(|line| line.split(' ').next()).unwrap();
    let told = run(&session.context, &["click", tell]).unwrap();
    assert_eq!(told.text, "the page changed: \"told\"");
}

#[test]
fn a_click_that_closes_its_tab_ran_and_says_so() {
    let session = Session::open(
        "<title>Opener</title><button id=pop onclick=\"window.open('about:blank').document.write(\
         '<title>Popup</title><button id=close onclick=window.close()>Close</button>')\">pop</button>",
    );
    let said = |words: &[&str]| run(&session.context, words);
    let opened = said(&["click", "#pop"]).unwrap();
    assert_eq!(opened.json["effect"]["page"], "opened", "{}", opened.text);
    let closed = said(&["click", "#close"]).unwrap();
    assert_eq!(closed.json["effect"]["page"], "closed", "{}", closed.text);
    assert!(closed.text.starts_with("closed the tab"), "{}", closed.text);
    assert_eq!(said(&["get", "title"]).unwrap().text, "Opener");
}
