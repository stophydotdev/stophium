use super::{Line, MAX_CHARS, Rendered, take};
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
        "  @ref required textbox Email = ada@example.com",
        "  @ref checked checkbox Remember me",
        "  @ref collapsed combobox = Two",
        "    option \"One\"",
        "    selected option \"Two\"",
        "  @ref disabled button Continue",
        "  @ref link Help",
    ];
    assert_eq!(body(&snapshot), expected.join("\n"));
    assert_eq!(snapshot.refs.len(), 5);
}

#[test]
fn a_name_that_could_pass_for_a_value_is_quoted() {
    let line = |name: &str, value: Option<&str>| {
        let line = Line {
            depth: 0,
            reference: "@3nwi".parse().ok(),
            role: "textbox".to_owned(),
            name: name.to_owned(),
            value: value.map(str::to_owned),
            states: Vec::new(),
            row: None,
            placeholder: None,
        };
        line.to_string()
    };
    assert_eq!(line("Plan", Some("Pro")), "@3nwi textbox Plan = Pro");
    assert_eq!(
        line("Save\u{2028}now", None),
        "@3nwi textbox \"Save\\u{2028}now\""
    );
    assert_eq!(line("Plan = Pro", None), r#"@3nwi textbox "Plan = Pro""#);
    assert_eq!(line("", Some("Filled")), "@3nwi textbox = Filled");
    assert_eq!(line("= Filled", None), r#"@3nwi textbox "= Filled""#);
    assert_eq!(
        line("Plan", Some("= Pro")),
        r#"@3nwi textbox Plan = "= Pro""#
    );
}

#[test]
fn a_named_section_shows_with_nothing_inside() {
    let session = Session::open(
        "<div role=alertdialog aria-label='Session expired'><span aria-hidden=true>x</span></div><nav></nav>",
    );
    assert_eq!(body(&snapshot(&session)), "alertdialog \"Session expired\"");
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
        .all(|line| line.starts_with('@'));
    assert!(flat, "{}", interactive.text);

    let capped = take(&mut frame, true, 500).unwrap();
    let kept: usize = capped
        .text
        .lines()
        .skip(1)
        .filter(|line| line.starts_with('@'))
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

/// A custom dropdown and two toggles a page made of `<div>`s and `<span>`s with a pointer
/// cursor, a framework root that listens for clicks without one, and two regions styled to
/// scroll, only one of which overflows.
const POINTERS: &str =
    "<meta charset=utf-8><style>.pick, .seg span { cursor: pointer } .menu { display: none }
  .open .menu { display: block } .log { height: 40px; overflow: auto }</style>
  <div class=pick onclick=\"this.classList.toggle('open')\"><span>Choose</span> ▾
  <div class=menu><div>One</div><div>Two</div></div></div>
  <div class=seg><span>Monthly</span><span>Yearly</span></div>
  <div id=root onclick=\"\"><button>Real</button></div>
  <a href=#1><span style='cursor: pointer' onclick=''>[</span>1]</a>
  <div class=log><p>1</p><p>2</p><p>3</p><p>4</p></div><div class=log>short</div>";

#[test]
fn what_takes_clicks_or_scrolls_gets_a_ref() {
    let session = Session::open(POINTERS);
    let interactive = || body(&take(&mut session.scope().frame, true, MAX_CHARS).unwrap());
    let shut = "@ref clickable Choose ▾\n@ref clickable Monthly\n@ref clickable Yearly\n\
                @ref button Real\n@ref link [1]\n@ref scrollable generic";
    assert_eq!(interactive(), shut);
    crate::testing::run(&session.context, &["click", ".pick"]).unwrap();
    let open = interactive();
    let options = "@ref clickable Choose ▾\n@ref clickable One\n@ref clickable Two\n";
    assert!(open.starts_with(options), "{open}");
}

#[test]
fn a_region_that_scrolls_gets_a_ref_after_many_styled_to_that_do_not() {
    let boxes = "<div style='overflow: auto'>box</div>".repeat(42);
    let log = "<div style='overflow: auto; height: 40px'><p>1</p><p>2</p><p>3</p><p>4</p></div>";
    let session = Session::open(&format!("{boxes}{log}"));
    let interactive = body(&take(&mut session.scope().frame, true, MAX_CHARS).unwrap());
    assert_eq!(interactive, "@ref scrollable generic");
}

#[test]
fn controls_that_share_a_name_say_which_row_they_are_in() {
    let items = ["Red scarf", "Blue mug", "Blue mug stand"]
        .map(|item| format!("<li><span>{item}</span> <button>Delete</button></li>"));
    let table = "<table><tr><td>Lamp</td><td>$5</td><td><a href=#1>Edit</a></td></tr>\
                 <tr><td>Desk</td><td>$90</td><td><a href=#2>Edit</a></td></tr></table>";
    let session = Session::open(&format!(
        "<ul>{}</ul>{table}<button>Save</button>",
        items.concat()
    ));
    let interactive = take(&mut session.scope().frame, true, MAX_CHARS).unwrap();
    let named = "@ref button Delete (in Red scarf)\n@ref button Delete (in Blue mug)\n\
                @ref button Delete (in Blue mug stand)\n@ref link Edit (in Lamp $5)\n\
                @ref link Edit (in Desk $90)\n@ref button Save";
    assert_eq!(body(&interactive), named);
    assert_eq!(
        interactive.refs[0].name, "Delete",
        "the name stays the control's own"
    );
}

#[test]
fn an_empty_field_shows_a_placeholder_its_name_hides() {
    let session = Session::open(
        "<input aria-label='Add recipient' placeholder='Type an address, then press Enter'>\
         <input placeholder=Search><input aria-label=Code placeholder=Code>\
         <input aria-label=City placeholder='Start typing' value=Lima>",
    );
    let interactive = take(&mut session.scope().frame, true, MAX_CHARS).unwrap();
    let lines = "@ref textbox Add recipient (placeholder: Type an address, then press Enter)\n\
                 @ref textbox Search\n@ref textbox Code\n@ref textbox City = Lima";
    assert_eq!(body(&interactive), lines);
}
