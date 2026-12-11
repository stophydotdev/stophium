use crate::failure::Code;
use crate::testing::{Session, run};

#[test]
fn failures_that_need_other_advice_than_their_code_say_what_works() {
    let session = Session::open(
        "<input type=range id=range><input id=field onfocus='other.focus()'><input id=other>",
    );
    let next = |words: &[&str]| {
        let failure = run(&session.context, words).unwrap_err();
        let next = failure.json()["error"]["next"].as_str().unwrap().to_owned();
        (failure.code, next)
    };
    let (slid, slider) = next(&["fill", "#range", "35"]);
    assert_eq!(slid, Code::NotEditable);
    assert!(slider.contains("`press ArrowRight`"), "{slider}");
    let (took, stolen) = next(&["fill", "#field", "x"]);
    assert_eq!(took, Code::Covered);
    assert!(stolen.starts_with("The page moved the focus"), "{stolen}");
}
