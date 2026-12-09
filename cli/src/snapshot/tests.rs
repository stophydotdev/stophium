use super::{Options, Rendered, take};
use crate::element;
use crate::failure::Code;
use crate::reference::Ref;
use crate::target::{self, Target};
use crate::testing::Session;

/// The snapshot's element lines with every ref written `@ref`.
fn body(snapshot: &Rendered) -> String {
    snapshot
        .text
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

fn find(snapshot: &Rendered, name: &str) -> Target {
    let Some(labelled) = snapshot.refs.iter().find(|labelled| labelled.name == name) else {
        panic!("no ref named {name} in\n{}", snapshot.text);
    };
    Target::Ref(labelled.reference)
}

#[test]
fn a_form_reads_as_compact_text() {
    let session = Session::open(concat!(
        "<title>Sign in</title><h1>Sign in</h1>",
        "<p>Welcome <b>back</b>, friend.</p>",
        "<form><label>Email <input value=ada@example.com required></label>",
        "<label><input type=checkbox checked> Remember me</label>",
        "<select><option>One<option selected>Two</select>",
        "<button disabled>Continue</button> | <a href=/help>Help</a></form>",
    ));
    let snapshot = take(&mut session.scope().frame, Options::default()).unwrap();
    assert!(
        snapshot.text.starts_with("page \"Sign in\" data:"),
        "{}",
        snapshot.text
    );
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
    assert_eq!(snapshot.refs.len(), 5);
}

#[test]
fn stale_refs_fail_instead_of_reaching_another_element() {
    let session = Session::open("<button>Keep</button><button>Drop</button><button>Hide</button>");
    let mut frame = session.scope().frame;
    let snapshot = take(&mut frame, Options::default()).unwrap();
    session.eval(
        "const [, drop, hide] = document.querySelectorAll('button'); drop.remove(); hide.hidden = true",
    );
    let dropped = target::find(&mut frame, &find(&snapshot, "Drop")).unwrap_err();
    assert_eq!(dropped.code, Code::StaleRef);
    assert!(
        dropped.message.ends_with("is no longer on the page"),
        "{dropped}"
    );
    let hidden = target::find(&mut frame, &find(&snapshot, "Hide")).unwrap();
    assert!(!element::state(&mut frame, &hidden).unwrap().visible());

    session.goto("<button>Keep</button><button>Other</button>");
    let mut after = session.scope().frame;
    let navigated = target::find(&mut after, &find(&snapshot, "Keep")).unwrap_err();
    assert_eq!(navigated.code, Code::StaleRef);
    assert!(
        navigated.message.ends_with("is from an earlier page"),
        "{navigated}"
    );
}

#[test]
fn interactive_only_lists_refs_flat_and_the_cap_reports_the_cut() {
    let links = (1..=300)
        .map(|n| format!("<li>item {n} <a href=/{n}>open {n}</a>"))
        .collect::<Vec<_>>()
        .concat();
    let session = Session::open(&format!("<h1>List</h1><nav><ul>{links}</ul></nav>"));
    let mut frame = session.scope().frame;
    let full = take(&mut frame, Options::default()).unwrap();
    assert_eq!(full.text.lines().count(), 1 + 602);
    assert_eq!(full.text.lines().nth(2), Some("navigation"));
    assert_eq!(full.text.lines().nth(3), Some("  item 1"));

    let flat = Options {
        interactive: true,
        ..Options::default()
    };
    let interactive = take(&mut frame, flat).unwrap();
    assert_eq!(interactive.refs.len(), 300);
    assert!(
        interactive
            .text
            .lines()
            .skip(1)
            .all(|line| line.starts_with("@e"))
    );

    let capped = take(
        &mut frame,
        Options {
            max_chars: 500,
            ..flat
        },
    )
    .unwrap();
    let kept: usize = capped
        .text
        .lines()
        .skip(1)
        .filter(|line| line.starts_with("@e"))
        .map(|line| line.len() + 1)
        .sum();
    assert!(kept <= 500 && kept > 450, "{kept}");
    let cut = 300 - capped.refs.len();
    assert!(
        capped
            .text
            .ends_with(&format!("… {cut} more lines cut ({cut} with refs)")),
        "{}",
        capped.text
    );
}
