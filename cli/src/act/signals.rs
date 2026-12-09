//! What a page sees of the CLI driving it, checked against what a person's browser shows.

use serde_json::{Value, json};

use super::{ActCommand, run};
use crate::testing::Session;

/// Logs the events detection scripts read to `<html data-log>` as JSON, which the tests
/// read from their isolated world. `previous` is the event logged just before.
const LOG: &str = "<script>const root = document.documentElement, log = []; let previous = '';
  for (const type of ['wheel', 'scroll', 'pointerdown', 'mousedown', 'focus', 'keydown', 'keyup', 'input'])
    addEventListener(type, (e) => {
      log.push({type, previous, target: e.target.id ?? '', x: e.clientX, y: e.clientY,
        pressure: e.pressure, key: e.key, code: e.code, input: e.inputType, delta: e.deltaY,
        at: e.timeStamp, scrolled: scrollY});
      previous = type;
      root.dataset.log = JSON.stringify(log);
    }, true);</script>";

fn events(session: &Session, kind: &str) -> Vec<Value> {
    let log = session.eval("document.documentElement.dataset.log ?? '[]'");
    let log: Vec<Value> = serde_json::from_str(log.as_str().unwrap()).unwrap();
    log.into_iter()
        .filter(|event| event["type"] == kind)
        .collect()
}

fn act(session: &Session, command: ActCommand) {
    run(&session.context, command).unwrap();
}

#[test]
fn the_window_is_maximized_and_has_the_focus() {
    let session = Session::open("<p>window</p>");
    let window = session.eval(
        "[outerWidth - screen.availWidth, outerHeight - screen.availHeight, screenX - screen.availLeft,
          screenY - screen.availTop, screen.width, screen.height, screen.height - screen.availHeight,
          document.hasFocus()]",
    );
    assert_eq!(
        window,
        json!([0, 0, 0, 0, 1920, 1080, 48, true]),
        "a window maximized above a taskbar on a common screen, with the focus"
    );
}

#[test]
fn fields_are_clicked_into_and_typed_key_by_key() {
    let session = Session::open(&format!("{LOG}<input id=name value=old><input id=next>"));
    act(
        &session,
        ActCommand::Fill {
            target: "#name".to_owned(),
            text: "Ada".to_owned(),
        },
    );
    assert_eq!(session.eval("document.querySelector('#name').value"), "Ada");
    let field_focus = || {
        let focus = events(&session, "focus");
        focus.into_iter().filter(|event| event["target"] == "name")
    };
    let focus: Vec<Value> = field_focus().collect();
    assert_eq!(focus[0]["previous"], "mousedown", "{focus:?}");
    let downs = events(&session, "keydown");
    let keys: Vec<&str> = downs
        .iter()
        .filter_map(|down| down["key"].as_str())
        .collect();
    assert_eq!(
        keys,
        ["Control", "a", "Shift", "A", "d", "a"],
        "select all, then type"
    );
    let inputs = events(&session, "input");
    assert_eq!(inputs.len(), 3, "one input per key: {inputs:?}");
    let at = |events: &[Value]| {
        events.iter().find(|event| event["key"] == "d").unwrap()["at"]
            .as_f64()
            .unwrap()
    };
    let held = at(&events(&session, "keyup")) - at(&downs);
    assert!(held >= 50.0, "keys stay down like a person's, not {held}ms");

    act(
        &session,
        ActCommand::Type {
            target: "#name".to_owned(),
            text: "!".to_owned(),
        },
    );
    assert_eq!(
        field_focus().count(),
        1,
        "a field that has the focus is not clicked again"
    );
}

#[test]
fn presses_land_on_whole_pixels_around_the_middle_with_pressure() {
    let session = Session::open(&format!(
        "{LOG}<button id=wide style='margin:40px;width:200px;height:60px'>wide</button>"
    ));
    for _ in 0..5 {
        act(
            &session,
            ActCommand::Click {
                target: "#wide".to_owned(),
            },
        );
    }
    let downs = events(&session, "pointerdown");
    assert_eq!(downs.len(), 5);
    let edges = session.eval(
        "(box => [box.left, box.right, box.top, box.bottom])(document.querySelector('#wide').getBoundingClientRect())",
    );
    let edge = |index: usize| edges[index].as_f64().unwrap();
    for down in &downs {
        let (x, y) = (down["x"].as_f64().unwrap(), down["y"].as_f64().unwrap());
        assert!(x.fract() == 0.0 && y.fract() == 0.0, "{down}");
        assert!(
            (edge(0)..edge(1)).contains(&x) && (edge(2)..edge(3)).contains(&y),
            "{down}"
        );
        assert_eq!(down["pressure"], 0.5, "a pressed mouse button reads 0.5");
    }
    let mut spots: Vec<(String, String)> = downs
        .iter()
        .map(|down| (down["x"].to_string(), down["y"].to_string()))
        .collect();
    spots.dedup();
    assert!(spots.len() > 1, "five presses on one pixel: {spots:?}");
}

#[test]
fn the_page_scrolls_by_wheel_notches_before_a_far_click() {
    let session = Session::open(&format!(
        "{LOG}<div style=height:3000px></div><button id=far onclick=\"this.textContent = 'hit'\">far</button>"
    ));
    act(
        &session,
        ActCommand::Click {
            target: "#far".to_owned(),
        },
    );
    assert_eq!(
        session.eval("document.querySelector('#far').textContent"),
        "hit"
    );
    let wheels = events(&session, "wheel");
    assert!(!wheels.is_empty(), "the page was scrolled by the wheel");
    assert!(
        wheels.iter().all(|wheel| wheel["delta"] == 100.0),
        "{wheels:?}"
    );
    let first_wheel = wheels[0]["at"].as_f64().unwrap();
    let scrolls = events(&session, "scroll");
    assert!(
        scrolls
            .iter()
            .all(|scroll| scroll["at"].as_f64().unwrap() > first_wheel),
        "no scroll comes before the wheel turns: {scrolls:?}"
    );
}
