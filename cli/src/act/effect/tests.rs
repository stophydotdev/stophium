use std::time::Duration;

use serde_json::Value;

use crate::commands;
use crate::failure::{Code, Ran};
use crate::testing::{self, Session, options, run};

/// A page whose controls each do one kind of thing, and the pages its links lead to.
fn pages(path: &str, _: u16) -> String {
    match path {
        "/next" => "<title>Next</title><p>the next page</p>".to_owned(),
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
<button id=later onclick=\"setTimeout(() => out.textContent = 'later', 300)\">later</button>
<p id=out></p>
<div id=menu><span>Account</span><ul><li><a href=#billing>Billing</a></ul></div>
<input id=search oninput=\"clearTimeout(this.timer); this.timer = setTimeout(() => hints.textContent = 'hints for ' + this.value, 300)\">
<p id=hints></p>
<promo-box></promo-box>
<a id=part href=#part>part</a> <a id=next href=/next>next</a> <a id=tab href=/next target=_blank>tab</a> <a id=challenge href=/fastly>challenge</a>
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
    assert_eq!(effect(&["click", "#later"]), "changed", "within the wait");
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
    let tab = said(&["click", "#tab"]);
    assert_eq!(tab.json["effect"]["page"], "opened", "{}", tab.text);
    assert!(tab.text.starts_with("opened tab "), "{}", tab.text);
    assert_eq!(
        said(&["get", "title"]).text,
        "Next",
        "commands use the new tab"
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
