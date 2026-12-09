//! `next-page`: finding the control that shows more of a list, clicking it as `click` does, and
//! waiting for the page to settle. The control comes from the accessibility tree; the only script
//! is one read of the page's own `rel=next` address, in the isolated world.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::perform::{Action, perform};
use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::frame::Frame;
use crate::input::Hand;
use crate::reference::Ref;
use crate::target::{self, Element, Target};

const POLL: Duration = Duration::from_millis(150);
/// A page that has changed is settled once it holds still this long.
const QUIET: Duration = Duration::from_millis(600);
/// A page that has not changed by then did not react to the click.
const NOTICE: Duration = Duration::from_millis(2_000);
const LIMIT: Duration = Duration::from_secs(15);

/// The address the page itself gives for its next page, from an `<a>` or a `<link>`.
const REL_NEXT: &str = "function () {
  return this.ownerDocument.querySelector('a[rel~=next][href], link[rel~=next][href]')?.href ?? null;
}";

/// What a control that shows more calls itself, apart from an arrow before or after it.
const NAMES: &[&str] = &["next", "next page", "load more", "show more"];
const FORWARD: &[char] = &['›', '»', '→', '>'];

/// The control `next-page` clicks.
struct Control {
    node: u64,
    role: String,
    name: String,
}

pub(super) fn next_page(frame: &mut Frame, hand: &mut Hand) -> Result<Output> {
    let control = find(frame)?;
    let reference = Ref {
        node: control.node,
        document: frame.tag()?,
    };
    let target = format!("{reference} {} {:?}", control.role, control.name);
    let element = Element {
        node: control.node,
        name: target.clone(),
    };
    let before = signature(frame)?;
    perform(frame, hand, &element, &Action::Click)?;
    let changed = settle(frame, &before)?;
    let url = frame
        .info()?
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let after = if changed {
        format!("the page changed, now at {url}")
    } else {
        "the page did not change".to_owned()
    };
    Ok(Output {
        text: format!("clicked {target}; {after}"),
        json: json!({
            "action": "clicked",
            "target": target,
            "role": control.role,
            "name": control.name,
            "ref": reference.to_string(),
            "changed": changed,
            "url": url,
        }),
    })
}

/// The first control, in this order: the link to the page's `rel=next` address; a link or
/// button named like a next control; one with an `aria-label` that says next. Disabled and
/// hidden ones do not count.
fn find(frame: &mut Frame) -> Result<Control> {
    let tree = frame.call(
        "Accessibility.getFullAXTree",
        json!({"frameId": frame.place.id}),
    )?;
    let controls: Vec<&Value> = nodes(&tree)
        .filter(|node| {
            node.get("ignored") != Some(&Value::Bool(true))
                && matches!(text(node, "/role/value"), "link" | "button")
                && node.get("backendDOMNodeId").is_some()
                && property(node, "disabled") != Some(&Value::Bool(true))
        })
        .collect();
    let root = target::find(frame, &Target::Css("html".to_owned()))?;
    let rel = frame.call_on(root.node, REL_NEXT, &[])?;
    let found = controls
        .iter()
        .find(|node| rel.is_string() && property(node, "url") == Some(&rel))
        .or_else(|| {
            controls
                .iter()
                .find(|node| is_next(text(node, "/name/value")))
        })
        .or_else(|| controls.iter().find(|node| labelled_next(node)))
        .ok_or_else(|| {
            Failure::new(
                Code::NotFound,
                "no control for the next page: no rel=next link, no link or button named Next, \
                 Load more or Show more, and none labelled with next",
            )
        })?;
    Ok(Control {
        node: found
            .get("backendDOMNodeId")
            .and_then(Value::as_u64)
            .ok_or_else(|| Failure::new(Code::Protocol, "the control has no DOM node"))?,
        role: text(found, "/role/value").to_owned(),
        name: text(found, "/name/value").trim().to_owned(),
    })
}

/// Whether a name is `Next`, `Next page`, `Load more` or `Show more`, with or without an arrow
/// beside it, or is only an arrow.
fn is_next(name: &str) -> bool {
    let words = name
        .trim_matches(|character: char| character.is_whitespace() || FORWARD.contains(&character))
        .to_lowercase();
    NAMES.contains(&words.as_str()) || (words.is_empty() && !name.trim().is_empty())
}

fn labelled_next(node: &Value) -> bool {
    node.pointer("/name/sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|source| text(source, "/attribute") == "aria-label")
        .any(|source| {
            let label = source
                .pointer("/value/value")
                .or_else(|| source.pointer("/attributeValue/value"));
            label
                .and_then(Value::as_str)
                .is_some_and(|label| label.to_lowercase().contains("next"))
        })
}

/// The page's document and what it says, without the focus that the click moves.
fn signature(frame: &mut Frame) -> Result<(String, u64)> {
    let tree = frame.call(
        "Accessibility.getFullAXTree",
        json!({"frameId": frame.place.id}),
    )?;
    let mut hasher = DefaultHasher::new();
    for node in nodes(&tree) {
        text(node, "/role/value").hash(&mut hasher);
        text(node, "/name/value").hash(&mut hasher);
    }
    Ok((frame.loader()?, hasher.finish()))
}

/// Waits for the click's effect to come to rest, and says whether the page changed: a new
/// document, or new text in it. A page that shows no change by [`NOTICE`] did not react.
fn settle(frame: &mut Frame, before: &(String, u64)) -> Result<bool> {
    let started = Instant::now();
    let mut last = before.clone();
    let mut moved = Instant::now();
    loop {
        thread::sleep(POLL);
        match signature(frame) {
            Ok(now) if now != last => {
                last = now;
                moved = Instant::now();
            }
            Err(failure) if started.elapsed() >= LIMIT => return Err(failure),
            _ => {}
        }
        let changed = last != *before;
        let settled = changed && moved.elapsed() >= QUIET;
        if settled || (!changed && started.elapsed() >= NOTICE) || started.elapsed() >= LIMIT {
            return Ok(changed);
        }
    }
}

fn nodes(tree: &Value) -> impl Iterator<Item = &Value> {
    tree.get("nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn property<'v>(node: &'v Value, name: &str) -> Option<&'v Value> {
    node.get("properties")?
        .as_array()?
        .iter()
        .find(|property| text(property, "/name") == name)?
        .pointer("/value/value")
}

fn text<'v>(value: &'v Value, pointer: &str) -> &'v str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::is_next;
    use crate::batch::Line;
    use crate::commands::{self, Output};
    use crate::failure::{Code, Result};
    use crate::testing::{Session, options, serve};

    /// Each list is `/<kind>/<n>`, three pages long. `rel` links forward with `<a rel=next>`
    /// under an unrelated link that comes first; `link` only with `<link rel=next>` and a plain
    /// anchor; `button` with a Next button that goes by script. The last page has a disabled
    /// Next button and no more.
    fn lists(path: &str, _port: u16) -> String {
        let mut parts = path.trim_start_matches('/').split('/');
        let (kind, page) = (parts.next().unwrap_or(""), parts.next().unwrap_or("1"));
        let page: u32 = page.parse().unwrap_or(1);
        let to = format!("/{kind}/{}", page + 1);
        let more = match (page < 3, kind) {
            (false, _) => "<button disabled>Next ›</button>".to_owned(),
            (true, "rel") => format!("<a href=/other>Next</a><a rel=next href={to}>more</a>"),
            (true, "link") => format!("<link rel=next href={to}><a href={to}>continue</a>"),
            (true, _) => format!("<button onclick=\"location.href='{to}'\">Next ›</button>"),
        };
        format!("<meta charset=utf-8><title>page {page}</title><h1>page {page}</h1>{more}")
    }

    fn next_page(session: &Session) -> Result<Output> {
        let line = Line::parse(&["next-page".to_owned()]).unwrap();
        crate::session_command(line.command, &session.context)
    }

    fn title(session: &Session) -> String {
        session.eval("document.title").as_str().unwrap().to_owned()
    }

    #[test]
    fn names_that_say_next_match_with_or_without_an_arrow() {
        for name in [
            "Next",
            "Next ›",
            "next page »",
            "›",
            "→",
            "Load more",
            "Show more",
        ] {
            assert!(is_next(name), "{name}");
        }
        for name in ["", "Previous", "‹ Prev", "Next steps", "Nextdoor"] {
            assert!(!is_next(name), "{name}");
        }
    }

    #[test]
    fn next_page_follows_each_kind_of_control_to_the_last_page_and_fails_there() {
        let port = serve(lists);
        for kind in ["rel", "link", "button"] {
            let session = Session::new();
            let start = format!("http://127.0.0.1:{port}/{kind}/1");
            commands::open(&session.context, &start, &options(), Duration::ZERO).unwrap();
            let first = next_page(&session).unwrap();
            assert_eq!(first.json["changed"], true, "{kind}: {}", first.text);
            assert_eq!(title(&session), "page 2", "{kind}");
            assert!(first.json["ref"].as_str().unwrap().starts_with("@e"));
            next_page(&session).unwrap();
            assert_eq!(title(&session), "page 3", "{kind}");
            let last = next_page(&session).unwrap_err();
            assert_eq!(last.code, Code::NotFound, "{kind}: {last}");
            assert_eq!(title(&session), "page 3");
        }
    }

    #[test]
    fn next_page_settles_after_the_page_changes_itself_and_finds_a_label_that_says_next() {
        let session = Session::open("<button aria-label='Go to the next results'>⏵</button>");
        let labelled = next_page(&session).unwrap();
        assert_eq!(labelled.json["name"], "Go to the next results");
        assert_eq!(labelled.json["changed"], false);

        session.goto(
            "<ul id=items><li>one</li></ul><button onclick=\"setTimeout(() => \
             items.insertAdjacentHTML('beforeend', '<li>two</li>'), 300)\">Load more</button>",
        );
        let more = next_page(&session).unwrap();
        assert_eq!(more.json["changed"], true, "{}", more.text);
        assert_eq!(
            session.eval("document.getElementById('items').children.length"),
            2
        );

        session.goto("<p>nothing to see</p>");
        assert_eq!(next_page(&session).unwrap_err().code, Code::NotFound);
    }
}
