use crate::cli::testing::{Session, run};
use crate::failure::Code;

/// Fields in a closed shadow root, as on the `closedshadow` eval page, that show the values of
/// the first and last on `<html>`, where the test's isolated world reads them. The middle one
/// hands the focus on to the last as it takes it.
const CLOSED: &str = "<promo-box></promo-box><script>
customElements.define('promo-box', class extends HTMLElement {
  constructor() {
    super();
    const root = this.attachShadow({mode: 'closed'});
    root.innerHTML = '<input aria-label=Code><input aria-label=Decoy><input aria-label=Next>';
    const [code, decoy, next] = root.querySelectorAll('input');
    decoy.onfocus = () => next.focus();
    root.addEventListener('input', () =>
      document.documentElement.dataset.values = JSON.stringify([code.value, next.value]));
  }
});
</script>";

/// Editable regions: two that hand the focus on, as they take it, to a field in the open or
/// closed shadow root of a host inside them, which shows its value on `<html>`; one whose
/// middle is an editable region nested in it; and a plain one.
const EDITORS: &str = "<style>div { height: 60px } p, span { display: block; margin: 0; \
    height: 100% }</style>
<div id=open contenteditable>Draft <x-box mode=open></x-box></div>
<div id=closed contenteditable>Draft <x-box mode=closed></x-box></div>
<div id=nested contenteditable><p contenteditable=false><span contenteditable>x</span></p></div>
<div id=plain contenteditable>Draft</div><script>
customElements.define('x-box', class extends HTMLElement {
  connectedCallback() {
    const mode = this.getAttribute('mode'), root = this.attachShadow({mode});
    root.innerHTML = '<input size=4>';
    const field = root.firstChild;
    this.parentElement.onfocus = () => field.focus();
    field.oninput = () => document.documentElement.dataset[mode] = field.value;
  }
});
</script>";

#[test]
fn editable_regions_take_text_unless_the_focus_moves_into_a_shadow_root_inside() {
    let session = Session::open(EDITORS);
    for mode in ["open", "closed"] {
        let moved = run(&session.context, &["fill", &format!("#{mode}"), "sample"]).unwrap_err();
        assert_eq!(moved.code, Code::Covered, "{mode}: {moved}");
        let typed = session.eval(&format!("document.documentElement.dataset.{mode} ?? ''"));
        assert_eq!(
            typed, "",
            "{mode}: text never goes into the field that took the focus"
        );
    }
    let text = |id: &str| {
        run(&session.context, &["fill", &format!("#{id}"), "sample"]).unwrap();
        let shown = session.eval(&format!("document.querySelector('#{id}').innerText"));
        shown.as_str().unwrap().to_owned()
    };
    assert!(
        text("nested").contains("sample"),
        "a nested editable region takes it"
    );
    assert_eq!(text("plain"), "sample");
}

#[test]
fn fields_in_a_closed_shadow_root_take_text_unless_the_focus_moves_on() {
    let session = Session::open(CLOSED);
    let find = |words: &[&str]| run(&session.context, &[&["find", "label"], words].concat());
    find(&["Code", "fill", "SPRING"]).unwrap();
    find(&["Code", "type", "25"]).unwrap();
    let stolen = find(&["Decoy", "fill", "x"]).unwrap_err();
    assert_eq!(stolen.code, Code::Covered, "{stolen}");
    assert_eq!(
        session.eval("document.documentElement.dataset.values"),
        r#"["SPRING25",""]"#,
        "text never goes into the field that took the focus"
    );
}

/// Editable regions that are themselves hosts of a closed shadow root: one hands the focus, as
/// it takes it, to a field in its root, which shows its value on `<html>`; the other only
/// shows its own text through a slot.
const HOSTS: &str =
    "<div id=handing contenteditable>Draft</div><div id=slotted contenteditable>Draft</div>
<script>
for (const host of document.querySelectorAll('div')) {
  const root = host.attachShadow({mode: 'closed'});
  root.innerHTML = '<slot></slot>' + (host.id === 'handing' ? '<input size=4>' : '');
  const field = root.querySelector('input');
  if (field) {
    host.onfocus = () => field.focus();
    field.oninput = () => document.documentElement.dataset.typed = field.value;
  }
}
</script>";

#[test]
fn an_editable_region_takes_no_text_once_the_focus_moves_into_its_own_closed_shadow_root() {
    let session = Session::open(HOSTS);
    let moved = run(&session.context, &["fill", "#handing", "sample"]).unwrap_err();
    assert_eq!(moved.code, Code::Covered, "{moved}");
    let typed = session.eval("document.documentElement.dataset.typed ?? ''");
    assert_eq!(
        typed, "",
        "text never goes into the field that took the focus"
    );
    run(&session.context, &["fill", "#slotted", "sample"]).unwrap();
    let shown = session.eval("document.querySelector('#slotted').innerText");
    assert_eq!(shown, "sample");
}

/// An editable region that, when clicked, hands the focus to a separate editable region nested
/// in it and clears the selection.
const HANDING: &str = "<div id=outer contenteditable onclick=\"document.querySelector('#other')\
    .focus(); getSelection().removeAllRanges()\">Draft <p contenteditable=false>\
    <span id=other contenteditable>x</span></p></div>";

#[test]
fn an_editable_region_that_hands_the_focus_to_a_nested_one_takes_no_text_and_names_it() {
    let session = Session::open(HANDING);
    let shown = || session.eval("document.querySelector('#outer').innerText");
    let before = shown();
    let moved = run(&session.context, &["type", "#outer", "sample"]).unwrap_err();
    assert_eq!(moved.code, Code::Covered, "{moved}");
    assert!(moved.message.contains(r#"<span id="other">"#), "{moved}");
    assert_eq!(shown(), before, "no text goes in");
}
