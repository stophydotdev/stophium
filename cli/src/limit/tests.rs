use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::{Limits, Size, Time};
use crate::allow;
use crate::batch::Line;
use crate::commands::{Context, Output};
use crate::failure::{Code, Ran, Result};
use crate::testing::{Session, data_url};

const MB: u64 = 1 << 20;
const HEAD: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text";

fn run(context: &Context, words: &[&str]) -> Result<Output> {
    let argv: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    allow::run(Line::parse(&argv)?.command, context)
}

#[test]
fn limits_take_any_subset_of_keys_with_units() {
    let all: Limits = "time=30s, bytes=20MB,memory=1gb".parse().unwrap();
    assert_eq!(all.time, Some(Duration::from_secs(30)));
    assert_eq!(all.bytes, Some(20 * MB));
    assert_eq!(all.memory, Some(1 << 30));
    let some: Limits = "time=1500ms".parse().unwrap();
    assert_eq!(
        (some.time, some.bytes, some.memory),
        (Some(Duration::from_millis(1500)), None, None)
    );
    assert_eq!("".parse::<Limits>().unwrap(), Limits::default());
    for wrong in [
        "time=30",
        "time=0s",
        "bytes=-1mb",
        "bytes=1.5mb",
        "cpu=1s",
        "time",
        "memory=1tb",
    ] {
        assert!(wrong.parse::<Limits>().is_err(), "{wrong}");
    }
    assert_eq!(Size(20 * MB).to_string(), "20mb");
    assert_eq!(Size(10_700_000).to_string(), "10.2mb");
    assert_eq!(Size(576_052 * 1024).to_string(), "562.6mb");
    assert_eq!(Size(512 * 1024).to_string(), "512kb");
    assert_eq!(Time(Duration::from_millis(1500)).to_string(), "1500ms");
}

#[test]
fn a_command_past_its_time_limit_stops_with_timeout() {
    let hang = TcpListener::bind("127.0.0.1:0").unwrap();
    let page = format!("http://{}/", hang.local_addr().unwrap());
    thread::spawn(move || {
        hang.incoming()
            .flatten()
            .filter_map(page_or_hold)
            .collect::<Vec<_>>()
    });
    let session = Session::new();
    run(
        &session.command(),
        &["open", "--limit", "time=5s", "about:blank"],
    )
    .unwrap();

    let started = Instant::now();
    let stuck = run(&session.command(), &["open", &page]).unwrap_err();
    assert_eq!((stuck.code, stuck.ran), (Code::Timeout, Ran::Maybe));
    assert!(
        stuck.message.contains("`--limit time=5s`"),
        "{}",
        stuck.message
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );

    let waited = Instant::now();
    let long = run(&session.command(), &["wait", "20000"]).unwrap_err();
    assert_eq!(long.code, Code::Timeout);
    assert!(
        waited.elapsed() < Duration::from_secs(10),
        "{:?}",
        waited.elapsed()
    );
    assert_eq!(
        run(&session.command(), &["get", "text", "#out"])
            .unwrap()
            .text,
        "here"
    );
}

/// Answers the page, whose image never loads: its request is kept and never answered.
fn page_or_hold(mut stream: TcpStream) -> Option<TcpStream> {
    let mut request = String::new();
    BufReader::new(&stream).read_line(&mut request).ok();
    if !request.starts_with("GET / ") {
        return Some(stream);
    }
    write!(
        stream,
        "{HEAD}/html\r\n\r\n<p id=out>here</p><img src=/never>"
    )
    .ok();
    None
}

#[test]
fn past_its_byte_limit_a_tab_gets_no_more_from_the_network() {
    let (port, sent) = streaming();
    let session = Session::new();
    let page = format!("http://127.0.0.1:{port}/");
    let opened = run(&session.command(), &["open", "--limit", "bytes=3mb", &page]).unwrap();
    assert!(
        opened.text.contains("limit bytes reached"),
        "{}",
        opened.text
    );
    assert_eq!(opened.json["limit"]["reached"], "bytes");
    let received = opened.json["limit"]["received"].as_u64().unwrap();
    assert!((3 * MB..12 * MB).contains(&received), "{received}");
    thread::sleep(Duration::from_secs(1));
    let sent = sent.load(Ordering::Relaxed);
    assert!(
        sent < STREAMED / 2,
        "the server sent {sent} of {STREAMED} bytes"
    );

    let read = run(&session.command(), &["get", "text", "#out"]).unwrap();
    assert_eq!(
        read.json.get("limit"),
        None,
        "each command counts its own bytes"
    );
}

/// How much the streaming server sends for a frame, unless the browser stops reading.
const STREAMED: u64 = 64 * MB;

/// A page with a frame that streams [`STREAMED`] bytes at about 6 MB a second, and how many bytes
/// the server has written so far.
fn streaming() -> (u16, Arc<AtomicU64>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let sent = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&sent);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let counted = Arc::clone(&counted);
            thread::spawn(move || answer(stream, &counted));
        }
    });
    (port, sent)
}

fn answer(mut stream: TcpStream, sent: &AtomicU64) {
    let mut request = String::new();
    BufReader::new(&stream).read_line(&mut request).ok();
    if request.starts_with("GET / ") {
        write!(
            stream,
            "{HEAD}/html\r\n\r\n<p id=out>light</p><iframe src=/big></iframe>"
        )
        .ok();
        return;
    }
    let chunk = vec![b'a'; 64 << 10];
    write!(stream, "{HEAD}/plain\r\n\r\n").ok();
    while sent.load(Ordering::Relaxed) < STREAMED && stream.write_all(&chunk).is_ok() {
        sent.fetch_add(64 << 10, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_renderer_past_the_memory_limit_is_killed() {
    let session = Session::new();
    let page = data_url(concat!(
        "<p id=out>0</p><script>const kept = []; (function grow() {",
        "kept.push(new Uint8Array(32 << 20).fill(1));",
        "out.textContent = kept.length; setTimeout(grow, 10) })()</script>",
    ));
    run(
        &session.command(),
        &["open", "--limit", "memory=250mb", "about:blank"],
    )
    .unwrap();
    let started = Instant::now();
    let killed = run(&session.command(), &["open", &page])
        .and_then(|_| run(&session.command(), &["wait", "30000"]))
        .unwrap_err();
    assert_eq!(
        (killed.code, killed.ran),
        (Code::Limit, Ran::Maybe),
        "{}",
        killed.message
    );
    assert!(
        killed.message.contains("`--limit memory=250mb`"),
        "{}",
        killed.message
    );
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    let after = run(&session.command(), &["get", "url"]).unwrap();
    assert!(after.text.contains(" crashed"), "{}", after.text);
    assert!(!after.text.contains("held"), "{}", after.text);
    assert_eq!(
        after.json["dialogs"],
        serde_json::Value::Null,
        "{}",
        after.json
    );
    assert_eq!(
        after.json["crashed"].as_array().map(Vec::len),
        Some(1),
        "{}",
        after.json
    );
}
