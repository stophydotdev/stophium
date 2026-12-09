//! `next-page`: clicking the control that shows more of a list as `click` does, and waiting for
//! the page to settle.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::find::{control, element, text, tree};
use super::perform::{Action, perform};
use crate::commands::Output;
use crate::failure::Result;
use crate::form::Page;
use crate::frame::Frame;
use crate::input::Hand;
use crate::poll;

const POLL: Duration = Duration::from_millis(150);
/// A page that has changed is settled once it holds still this long.
const QUIET: Duration = Duration::from_millis(600);
/// A page that has neither changed nor started to load another by then did not react to the
/// click.
const NOTICE: Duration = Duration::from_millis(2_000);
const LIMIT: Duration = Duration::from_secs(15);
/// How long a page the click started to load may take to load, as long as `open` allows.
const LOAD: Duration = Duration::from_secs(30);

pub(super) fn next_page(frame: &mut Frame, hand: &mut Hand) -> Result<Output> {
    let control = control(frame)?;
    let (element, reference) = element(frame, &control)?;
    let before = signature(frame)?;
    page(frame).forget_loads();
    perform(frame, hand, &element, &Action::Click)?;
    let changed = settle(frame, &before)?;
    let info = frame.info()?;
    let url = info.get("url").and_then(Value::as_str).unwrap_or_default();
    let after = if changed {
        format!("the page changed, now at {url}")
    } else {
        "the page did not change".to_owned()
    };
    Ok(Output {
        text: format!("clicked {}; {after}", element.name),
        json: json!({
            "action": "clicked",
            "target": element.name,
            "role": text(&control, "/role/value"),
            "name": text(&control, "/name/value").trim(),
            "ref": reference.to_string(),
            "changed": changed,
            "url": url,
        }),
    })
}

/// The page's document and what it says, without the focus that the click moves.
fn signature(frame: &mut Frame) -> Result<(String, u64)> {
    let mut hasher = DefaultHasher::new();
    for node in tree(frame)? {
        text(&node, "/role/value").hash(&mut hasher);
        text(&node, "/name/value").hash(&mut hasher);
    }
    Ok((frame.loader()?, hasher.finish()))
}

/// Waits for the click's effect to come to rest, and says whether the page changed: a new
/// document, or new text in it. A document the click starts to load is waited for until it
/// loads, however slow its server; a page that neither changes nor starts to load another by
/// [`NOTICE`] did not react.
fn settle(frame: &mut Frame, before: &(String, u64)) -> Result<bool> {
    let started = Instant::now();
    let (mut last, mut moved) = (before.clone(), started);
    let settled = poll::until(LIMIT, POLL, || {
        let sample = signature(frame);
        match page(frame).follow(Duration::ZERO, LOAD) {
            Ok(false) => {}
            Ok(true) => return None,
            Err(failure) => return Some(Err(failure)),
        }
        if let Some(now) = sample.ok().filter(|now| *now != last) {
            (last, moved) = (now, Instant::now());
        }
        let changed = last != *before;
        let quiet = changed && moved.elapsed() >= QUIET;
        (quiet || (!changed && started.elapsed() >= NOTICE)).then_some(Ok(changed))
    });
    settled.unwrap_or_else(|| Ok(signature(frame)? != *before))
}

/// The frame as a page whose loads [`Page::follow`] can wait for.
fn page(frame: &mut Frame) -> Page<'_> {
    Page {
        connection: &mut frame.connection,
        session: &frame.place.session,
        frame: &frame.place.id,
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::commands::open;
    use crate::failure::Code;
    use crate::testing::run;
    use crate::testing::{Session, listen, options, serve};

    const SLOW: Duration = Duration::from_secs(3);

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

    /// Serves [`lists`] slowly: the second page after [`SLOW`] without a byte, the third at
    /// once up to its title, padded past what Chromium waits for, and the rest [`SLOW`] later.
    fn slow_lists(stream: &TcpStream) {
        let mut request = String::new();
        BufReader::new(stream).read_line(&mut request).ok();
        let path = request.split(' ').nth(1).unwrap_or("/");
        let page = lists(path, 0);
        let (head, rest) = page.split_at(page.find("<title>").unwrap_or(0));
        let mut writer = stream;
        if path.ends_with("/2") {
            thread::sleep(SLOW);
        }
        let ok = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n";
        write!(writer, "{ok}{head:2048}").ok();
        writer.flush().ok();
        if path.ends_with("/3") {
            thread::sleep(SLOW);
        }
        writer.write_all(rest.as_bytes()).ok();
    }

    #[test]
    fn next_page_follows_each_kind_of_control_to_the_last_page_and_waits_for_a_slow_one() {
        let quick = serve(lists);
        let slow = listen(|stream| slow_lists(&stream)).port();
        for (kind, port) in [
            ("rel", quick),
            ("link", quick),
            ("button", quick),
            ("rel", slow),
        ] {
            let session = Session::new();
            let start = format!("http://127.0.0.1:{port}/{kind}/1");
            open(&session.context, &start, &options(), Duration::ZERO).unwrap();
            next_page(&session, "page 2", port == slow);
            next_page(&session, "page 3", port == slow);
            let last = run(&session.context, &["next-page"]).unwrap_err();
            assert_eq!(last.code, Code::NotFound, "{kind}: {last}");
            assert_eq!(session.eval("document.title"), "page 3");
        }
    }

    /// Runs `next-page`, which has to report a change and end on the page titled `title`,
    /// after [`SLOW`] when the server is slow.
    fn next_page(session: &Session, title: &str, slow: bool) {
        let started = Instant::now();
        let next = run(&session.context, &["next-page"]).unwrap();
        assert_eq!(next.json["changed"], true, "{}", next.text);
        assert!(next.json["ref"].as_str().unwrap().starts_with("@e"));
        assert!(!slow || started.elapsed() > SLOW, "{:?}", started.elapsed());
        assert_eq!(session.eval("document.title"), title, "{}", next.text);
    }

    #[test]
    fn next_page_settles_after_the_page_changes_itself_and_finds_a_label_that_says_next() {
        let session = Session::open("<button aria-label='Go to the next results'>⏵</button>");
        let labelled = run(&session.context, &["next-page"]).unwrap();
        assert_eq!(labelled.json["name"], "Go to the next results");
        assert_eq!(labelled.json["changed"], false);

        session.goto(
            "<ul id=items><li>one</li></ul><button onclick=\"setTimeout(() => \
             items.insertAdjacentHTML('beforeend', '<li>two</li>'), 300)\">Load more</button>",
        );
        let more = run(&session.context, &["next-page"]).unwrap();
        assert_eq!(more.json["changed"], true, "{}", more.text);
        assert_eq!(
            session.eval("document.getElementById('items').children.length"),
            2
        );

        session.goto("<p>nothing to see</p>");
        assert_eq!(
            run(&session.context, &["next-page"]).unwrap_err().code,
            Code::NotFound
        );
    }
}
