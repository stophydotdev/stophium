use crate::failure::Code;
use crate::testing::{Session, run};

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
