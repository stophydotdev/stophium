use crate::{Browser, Error, Identity, Options, Ref, Snapshot, SnapshotOptions};

fn launch() -> Browser {
    let chrome = std::env::var_os("STOPHIUM_CHROME")
        .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
    let options = Options {
        identity: Identity {
            chrome: chrome.into(),
            ..Identity::default()
        },
        ..Options::default()
    };
    Browser::launch(&options).unwrap()
}

/// The snapshot's element lines with every ref written `@ref`.
fn body(snapshot: &Snapshot) -> String {
    snapshot
        .to_string()
        .lines()
        .skip(1)
        .map(|line| line.split(' ').map(hide_ref).collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn hide_ref(word: &str) -> &str {
    if word.parse::<Ref>().is_ok() {
        "@ref"
    } else {
        word
    }
}

fn find(snapshot: &Snapshot, name: &str) -> Ref {
    snapshot
        .nodes
        .iter()
        .find(|node| node.name == name)
        .and_then(|node| node.reference)
        .unwrap_or_else(|| panic!("no ref named {name} in\n{snapshot}"))
}

#[test]
fn a_form_reads_as_compact_text() {
    let browser = launch();
    let page = browser.new_page().unwrap();
    page.goto(concat!(
        "data:text/html,<title>Sign in</title><h1>Sign in</h1>",
        "<p>Welcome <b>back</b>, friend.</p>",
        "<form><label>Email <input value=ada@example.com required></label>",
        "<label><input type=checkbox checked> Remember me</label>",
        "<select><option>One<option selected>Two</select>",
        "<button disabled>Continue</button> | <a href=/help>Help</a></form>",
    ))
    .unwrap();
    let snapshot = page.snapshot().unwrap();
    assert_eq!(snapshot.title, "Sign in");
    assert_eq!(
        body(&snapshot),
        [
            "# Sign in",
            "Welcome back, friend.",
            "form",
            "  @ref textbox \"Email\" = \"ada@example.com\" required",
            "  @ref checkbox \"Remember me\" checked",
            "  @ref combobox = \"Two\" collapsed",
            "    option \"One\"",
            "    option \"Two\" selected",
            "  @ref button \"Continue\" disabled",
            "  @ref link \"Help\"",
        ]
        .join("\n")
    );
}

#[test]
fn refs_find_their_element_and_scroll_it_into_view() {
    let browser = launch();
    let page = browser.new_page().unwrap();
    page.goto(concat!(
        "data:text/html,<body style=margin:0>",
        "<button style=position:absolute;left:100px;top:200px;width:80px;height:40px>Buy</button>",
        "<div style=height:5000px></div><a href=/far>Far</a>",
    ))
    .unwrap();
    let snapshot = page.snapshot().unwrap();
    let buy = page.ref_box(find(&snapshot, "Buy")).unwrap();
    assert_eq!(
        (buy.x, buy.y, buy.width, buy.height),
        (100.0, 200.0, 80.0, 40.0)
    );
    assert_eq!(buy.center(), (140.0, 220.0));
    let far = page.ref_box(find(&snapshot, "Far")).unwrap();
    let viewport = page.evaluate("innerHeight").unwrap().as_f64().unwrap();
    assert!(far.y >= 0.0 && far.y + far.height <= viewport, "{far:?}");
}

#[test]
fn stale_refs_say_to_take_a_new_snapshot() {
    let browser = launch();
    let page = browser.new_page().unwrap();
    page.goto("data:text/html,<button>Keep</button><button>Drop</button><button>Hide</button>")
        .unwrap();
    let snapshot = page.snapshot().unwrap();
    page.evaluate("const [, drop, hide] = document.querySelectorAll('button'); drop.remove(); hide.hidden = true")
        .unwrap();
    let failure = |name| page.ref_box(find(&snapshot, name)).unwrap_err().to_string();
    assert!(
        failure("Drop").ends_with("is no longer on the page: take a new snapshot"),
        "{}",
        failure("Drop")
    );
    assert!(
        failure("Hide").ends_with("is hidden: it has no box on the page"),
        "{}",
        failure("Hide")
    );
    page.goto("data:text/html,<button>Keep</button><button>Other</button>")
        .unwrap();
    let navigated = page.ref_box(find(&snapshot, "Keep")).unwrap_err();
    assert!(
        matches!(&navigated, Error::Page(message) if message.ends_with("is from an earlier page: take a new snapshot")),
        "{navigated}"
    );
}

#[test]
fn interactive_only_lists_refs_flat_and_the_cap_reports_the_cut() {
    let browser = launch();
    let page = browser.new_page().unwrap();
    let links = (1..=300)
        .map(|n| format!("<li>item {n} <a href=/{n}>open {n}</a>"))
        .collect::<Vec<_>>()
        .concat();
    page.goto(&format!(
        "data:text/html,<h1>List</h1><nav><ul>{links}</ul></nav>"
    ))
    .unwrap();
    let full = page.snapshot().unwrap();
    assert_eq!((full.nodes.len(), full.cut_lines), (602, 0));
    assert_eq!(full.nodes[1].to_string(), "navigation");
    assert_eq!(full.nodes[2].to_string(), "  item 1");

    let interactive = page
        .snapshot_with(SnapshotOptions {
            interactive_only: true,
            ..SnapshotOptions::default()
        })
        .unwrap();
    assert_eq!(interactive.nodes.len(), 300);
    assert!(
        interactive
            .to_string()
            .lines()
            .skip(1)
            .all(|line| line.starts_with("@e"))
    );

    let capped = page
        .snapshot_with(SnapshotOptions {
            interactive_only: true,
            max_chars: 500,
        })
        .unwrap();
    let kept: usize = capped
        .nodes
        .iter()
        .map(|node| node.to_string().len() + 1)
        .sum();
    assert!(kept <= 500 && kept > 450, "{kept}");
    assert_eq!(capped.cut_lines, 300 - capped.nodes.len());
    assert_eq!(capped.cut_refs, capped.cut_lines);
    let note = format!("… {0} more lines cut ({0} with refs)\n", capped.cut_lines);
    assert!(capped.to_string().ends_with(&note), "{capped}");
}
