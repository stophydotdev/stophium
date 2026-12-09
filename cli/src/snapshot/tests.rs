use super::{MAX_CHARS, Rendered, take};
use crate::batch::{self, Ran};
use crate::commands::Context;
use crate::element;
use crate::failure::Code;
use crate::reference::Ref;
use crate::target::{self, Target};
use crate::testing::Session;

/// The snapshot's lines below the page line, with every ref written `@ref`.
pub(crate) fn body(snapshot: &Rendered) -> String {
    let hide = |word: &str| {
        if word.parse::<Ref>().is_ok() {
            "@ref".to_owned()
        } else {
            word.to_owned()
        }
    };
    let lines = snapshot
        .text
        .lines()
        .skip(1)
        .map(|line| line.split(' ').map(hide).collect::<Vec<_>>().join(" "));
    lines.collect::<Vec<_>>().join("\n")
}

pub(crate) fn named(snapshot: &Rendered, name: &str) -> Ref {
    let found = snapshot.refs.iter().find(|labelled| labelled.name == name);
    found
        .unwrap_or_else(|| panic!("no ref named {name} in\n{}", snapshot.text))
        .reference
}

pub(crate) fn snapshot(session: &Session) -> Rendered {
    take(&mut session.scope().frame, false, MAX_CHARS).unwrap()
}

/// Runs command lines on `context` one after another, as `batch` does.
pub(crate) fn run(context: &Context, lines: &[&[&str]]) -> Ran {
    let lines: Vec<Vec<String>> = lines
        .iter()
        .map(|line| line.iter().map(|word| (*word).to_owned()).collect())
        .collect();
    batch::run(context, batch::parse(&lines).unwrap())
}

#[test]
fn a_form_reads_as_compact_text() {
    let session = Session::open(concat!(
        "<title>Sign in</title><h1>Sign in</h1><p>Welcome <b>back</b>, friend.</p>",
        "<form><label>Email <input value=ada@example.com required></label>",
        "<label><input type=checkbox checked> Remember me</label>",
        "<select><option>One<option selected>Two</select>",
        "<button disabled>Continue</button> | <a href=/help>Help</a></form>",
    ));
    let snapshot = snapshot(&session);
    assert!(
        snapshot.text.starts_with("page \"Sign in\" data:"),
        "{}",
        snapshot.text
    );
    let expected = [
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
    ];
    assert_eq!(body(&snapshot), expected.join("\n"));
    assert_eq!(snapshot.refs.len(), 5);
}

#[test]
fn stale_refs_fail_instead_of_reaching_another_element() {
    let session = Session::open("<button>Keep</button><button>Drop</button><button>Hide</button>");
    let mut frame = session.scope().frame;
    let before = snapshot(&session);
    session.eval("const [, drop, hide] = document.querySelectorAll('button'); drop.remove(); hide.hidden = true");
    let dropped = target::find(&mut frame, &Target::Ref(named(&before, "Drop"))).unwrap_err();
    assert!(
        dropped.code == Code::StaleRef && dropped.message.ends_with("is no longer on the page"),
        "{dropped}"
    );
    let hidden = target::find(&mut frame, &Target::Ref(named(&before, "Hide"))).unwrap();
    assert!(!element::state(&mut frame, &hidden).unwrap().visible());

    session.goto("<button>Keep</button><button>Other</button>");
    let navigated = target::find(
        &mut session.scope().frame,
        &Target::Ref(named(&before, "Keep")),
    )
    .unwrap_err();
    assert!(
        navigated.code == Code::StaleRef && navigated.message.ends_with("is from an earlier page"),
        "{navigated}"
    );
}

#[test]
fn interactive_only_lists_refs_flat_and_the_cap_reports_the_cut() {
    let links: Vec<String> = (1..=300)
        .map(|n| format!("<li>item {n} <a href=/{n}>open {n}</a>"))
        .collect();
    let session = Session::open(&format!(
        "<h1>List</h1><nav><ul>{}</ul></nav>",
        links.concat()
    ));
    let mut frame = session.scope().frame;
    let full = take(&mut frame, false, MAX_CHARS).unwrap();
    assert_eq!(full.text.lines().count(), 1 + 602);
    assert_eq!(full.text.lines().nth(2), Some("navigation"));
    assert_eq!(full.text.lines().nth(3), Some("  item 1"));

    let interactive = take(&mut frame, true, MAX_CHARS).unwrap();
    assert_eq!(interactive.refs.len(), 300);
    let flat = interactive
        .text
        .lines()
        .skip(1)
        .all(|line| line.starts_with("@e"));
    assert!(flat, "{}", interactive.text);

    let capped = take(&mut frame, true, 500).unwrap();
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
