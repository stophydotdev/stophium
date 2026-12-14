use serde_json::json;

use crate::failure::{Code, Failure};
use crate::testing::{Session, run};

#[test]
fn elements_read_by_selector_and_ref() {
    let session = Session::open(concat!(
        "<p id=intro class='lead big'>Hello <b>there</b></p>",
        "<input id=name value=Ada><input type=checkbox id=tick checked>",
        "<button disabled>Off</button><button style=visibility:hidden>Ghost</button>",
        "<input type=checkbox id=styled checked disabled style=display:none>",
        "<div id=box style='position:absolute;left:10px;top:20px;width:30px;height:40px'></div>",
    ));
    let run = |words: &[&str]| Ok::<_, Failure>(run(&session.context, words)?.json);
    let value = |words: &[&str]| run(words).map(|json| json["value"].clone());
    assert_eq!(value(&["get", "text", "#intro"]).unwrap(), "Hello there");
    assert_eq!(value(&["get", "html", "p"]).unwrap(), "Hello <b>there</b>");
    assert_eq!(value(&["get", "value", "#name"]).unwrap(), "Ada");
    assert_eq!(value(&["get", "attr", "p", "class"]).unwrap(), "lead big");
    assert!(value(&["get", "attr", "p", "title"]).unwrap().is_null());
    let attr = |name| crate::testing::run(&session.context, &["get", "attr", "p", name]);
    assert_eq!(attr("title").unwrap().text, "null");
    assert_eq!(attr("class").unwrap().text, "\"lead big\"");
    let failed = |words: &[&str]| value(words).unwrap_err().code;
    assert_eq!(failed(&["get", "text", "main"]), Code::NotFound);
    assert_eq!(failed(&["get", "text", "p["]), Code::Usage);
    assert_eq!(value(&["get", "count", "input"]).unwrap(), 3);
    assert_eq!(value(&["get", "count", "main"]).unwrap(), 0);
    assert_eq!(failed(&["get", "count", "p["]), Code::Usage);
    let corner = run(&["get", "box", "#box"]).unwrap();
    let sides = json!({"x": 10.0, "y": 20.0, "width": 30.0, "height": 40.0});
    assert_eq!(corner["value"], sides);
    let text = crate::testing::run(&session.context, &["get", "box", "#box"]);
    let text = text.unwrap().text;
    assert_eq!(text, "x: 10\ny: 20\nwidth: 30\nheight: 40");
    assert!(
        value(&["get", "box", "#styled"]).unwrap().is_null(),
        "no box"
    );
    let named = value(&["get", "styles", "#box", "width", "position"]).unwrap();
    assert_eq!(named, json!({"width": "30px", "position": "absolute"}));
    let every = value(&["get", "styles", "#box"]).unwrap();
    assert!(every.as_object().unwrap().len() > 100, "{every}");

    let refs = run(&["snapshot", "-i"]).unwrap()["refs"].clone();
    assert_eq!(refs[2]["name"], "Off");
    let off = refs[2]["ref"].as_str().unwrap();
    assert_eq!(value(&["get", "count", off]).unwrap(), 1);
    let answers = [
        ("enabled", off, false),
        ("visible", off, true),
        ("visible", "button + button", false),
        ("checked", "#tick", true),
        ("checked", "#name", false),
        ("checked", "#styled", true),
        ("enabled", "#styled", false),
    ];
    for (what, target, expected) in answers {
        let answer = value(&["is", what, target]).unwrap();
        assert_eq!(answer, expected, "is {what} {target}");
    }
}

#[test]
fn text_cut_through_an_emoji_reads_with_a_replacement_character() {
    let session = Session::open(
        "<p id=cut></p><script>cut.textContent = 'x' + String.fromCharCode(0xD800) + 'y'</script>",
    );
    let read = run(&session.context, &["get", "text", "#cut"]).unwrap();
    assert_eq!(read.text, "x\u{fffd}y");
}
