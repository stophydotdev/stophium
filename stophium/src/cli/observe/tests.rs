use crate::cli::testing::{Session, data_url, run, serve};

const LIST: &str = concat!(
    "<title>List</title><h1>List</h1><ul id=items><li>First</li></ul>",
    "<button onclick=\"items.insertAdjacentHTML('beforeend', '<li>Second <a href=/x>Open</a></li>')\">Add</button>",
    "<button onclick=\"items.replaceChildren()\">Clear</button>",
    "<input aria-label=Note>",
);

#[test]
fn actions_print_what_changed_with_refs_that_stay_the_same() {
    let session = Session::open(LIST);
    let context = &session.context;
    let snapshot = run(context, &["snapshot"]).unwrap();
    let refs = &snapshot.json["refs"];
    let named = |name: &str| {
        let found = refs.as_array().unwrap().iter().find(|r| r["name"] == name);
        found.unwrap()["ref"].as_str().unwrap().to_owned()
    };
    let (add, clear, note) = (named("Add"), named("Clear"), named("Note"));

    let added = run(context, &["click", &add]).unwrap();
    assert_eq!(added.json["page"]["kind"], "diff", "{}", added.text);
    let diff = added.json["page"]["diff"].as_str().unwrap();
    assert!(diff.starts_with("page changed: 2 added"), "{diff}");
    assert!(
        diff.contains("+ Second") && diff.contains("link Open"),
        "{diff}"
    );

    let filled = run(context, &["fill", &note, "milk"]).unwrap();
    let field = filled.json["page"]["diff"].as_str().unwrap();
    assert!(
        field.contains(&format!("~ {note} textbox Note = milk")),
        "{field}"
    );

    let unchanged = run(context, &["snapshot", "--diff"]).unwrap();
    assert_eq!(unchanged.text, "no change since the last snapshot");
    assert_eq!(unchanged.json["kind"], "unchanged");

    let cleared = run(context, &["click", &clear]).unwrap();
    let gone = cleared.json["page"]["diff"].as_str().unwrap();
    assert!(
        gone.contains("- First") && gone.contains("- Second"),
        "{gone}"
    );
}

#[test]
fn a_new_page_prints_whole_and_a_batch_prints_once_at_its_end() {
    let session = Session::open(LIST);
    let context = &session.context;
    let other = data_url("<title>Other</title><p>Elsewhere</p>");
    let opened = run(context, &["open", &other]).unwrap();
    assert_eq!(opened.json["page"]["kind"], "snapshot", "{}", opened.text);
    assert!(opened.text.contains("page \"Other\""), "{}", opened.text);

    run(context, &["open", &data_url(LIST)]).unwrap();
    let lines = vec![vec!["click".to_owned(), "button".to_owned()]; 2];
    let ran = crate::cli::batch::run(context, crate::cli::batch::parse(&lines).unwrap());
    assert!(ran.failure.is_none());
    assert!(ran.outputs[0].json.get("page").is_none());
    let diff = ran.outputs[1].json["page"]["diff"].as_str().unwrap();
    assert!(diff.starts_with("page changed: 4 added"), "{diff}");
}

const FORM: &str = concat!(
    "<form onsubmit=\"event.preventDefault(); email.setAttribute('aria-invalid', 'true'); ",
    "note.textContent = 'Wrong password'\"><input id=email aria-label=Email>",
    "<button>Sign in</button><p id=note></p></form>",
    "<button id=cart onclick=\"document.body.insertAdjacentHTML('beforeend', ",
    "'<div role=dialog aria-label=Cart><p>1 item</p></div>')\">Cart</button>",
    "<a href=/next>Next</a>",
);

#[test]
fn actions_say_what_they_did_without_a_snapshot() {
    let port = serve(|path, _| match path {
        "/next" => "<title>Next</title><p>Next page</p>".to_owned(),
        _ => FORM.to_owned(),
    });
    let session = Session::new();
    let site = format!("http://127.0.0.1:{port}/");
    run(&session.context, &["open", &site]).unwrap();
    let outcome = |target: &str| {
        let done = run(&session.context, &["click", target]).unwrap();
        let said = done.json["outcome"].as_array().unwrap().clone();
        said.iter()
            .map(|line| line.as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let signed = outcome("form button");
    assert!(signed[0].starts_with("invalid: @") && signed[0].ends_with("invalid textbox Email"));
    assert_eq!(signed[1], "error shown: Wrong password", "{signed:?}");
    assert_eq!(outcome("#cart"), ["opened: dialog \"Cart\""]);
    assert_eq!(outcome("a"), [format!("navigated to {site}next")]);
}
