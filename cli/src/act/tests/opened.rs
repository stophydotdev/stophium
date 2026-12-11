use crate::testing::{Session, run};

#[test]
fn a_select_a_click_opened_still_takes_the_option_asked_for() {
    let session = Session::open(
        "<select id=country><option value=''>Select…</option><option value=US>United States</option>\
         <option value=GB>United Kingdom</option><option value=FR>France</option></select>\
         <input type=checkbox id=terms>",
    );
    let cli = |words: &[&str]| run(&session.context, words).unwrap();
    cli(&["click", "#country"]);
    cli(&["select", "#country", "United Kingdom"]);
    cli(&["click", "#terms"]);
    assert_eq!(cli(&["get", "value", "#country"]).text, "GB");
}
