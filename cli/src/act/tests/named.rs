use crate::failure::Code;
use crate::testing::{Session, run};

#[test]
fn text_and_role_targets_work_wherever_a_ref_does() {
    let session = Session::open(
        "<label>Email <input id=email></label>\
         <button onclick=\"this.textContent = 'sent'\">Send it</button>",
    );
    let cli = |words: &[&str]| run(&session.context, words);
    let filled = cli(&["fill", "role=textbox[name=\"email\"]", "a@b.c"]).unwrap();
    assert_eq!(
        filled.json["target"],
        "@5 textbox \"Email\"".replace("@5", &ref_of(&filled))
    );
    assert_eq!(cli(&["get", "value", "#email"]).unwrap().text, "a@b.c");
    cli(&["type", "!"]).unwrap();
    let typed = cli(&["get", "value", "#email"]).unwrap().text;
    assert_eq!(typed, "a@b.c!", "type with no target types at the focus");
    assert_eq!(
        cli(&["click", "text=Send it"]).unwrap().text,
        "the page changed: \"sent\""
    );
    assert_eq!(cli(&["get", "text", "text=sent"]).unwrap().text, "sent");
    let wrong = cli(&["click", "button:has-text('x')"]).unwrap_err();
    assert_eq!(wrong.code, Code::Usage);
    assert!(
        wrong.message.contains("`text=<words it shows>`"),
        "{}",
        wrong.message
    );
    let none = cli(&["click", "role=button[name=Cancel]"]).unwrap_err();
    assert_eq!(none.code, Code::NotFound, "{none}");
}

/// The ref at the start of the element a command named.
fn ref_of(output: &crate::commands::Output) -> String {
    let target = output.json["target"].as_str().unwrap_or_default();
    target.split(' ').next().unwrap_or_default().to_owned()
}
