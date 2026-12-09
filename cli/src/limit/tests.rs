use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::{Limits, SIZES, TIMES, written};
use crate::allow;
use crate::batch::Line;
use crate::commands::Output;
use crate::failure::{Code, Ran, Result};
use crate::testing::{Session, data_url, listen};

const MB: u64 = 1 << 20;
/// How much the streaming frame sends, unless the browser stops reading.
const STREAMED: u64 = 64 * MB;

fn run(session: &Session, words: &[&str]) -> Result<Output> {
    let argv: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    allow::run(Line::parse(&argv)?.command, &session.command())
}

/// A server for `/hang`, whose image never loads, and `/stream`, whose frame streams
/// [`STREAMED`] bytes at about 6 MB a second; and how many bytes it has streamed.
fn server() -> (String, Arc<AtomicU64>) {
    let sent = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&sent);
    let address = listen(move |stream| answer(stream, &counted));
    (format!("http://{address}"), sent)
}

fn answer(mut stream: TcpStream, sent: &AtomicU64) {
    let mut request = String::new();
    BufReader::new(&stream).read_line(&mut request).ok();
    let head = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text";
    let page = match request.split(' ').nth(1).unwrap_or_default() {
        "/hang" => "<p id=out>here</p><img src=/never>",
        "/stream" => "<p id=out>light</p><iframe src=/big></iframe>",
        "/big" => "",
        _ => return thread::sleep(Duration::from_secs(600)),
    };
    if !page.is_empty() {
        write!(stream, "{head}/html\r\n\r\n{page}").ok();
        return;
    }
    write!(stream, "{head}/plain\r\n\r\n").ok();
    let chunk = vec![b'a'; 64 << 10];
    while sent.load(Ordering::Relaxed) < STREAMED && stream.write_all(&chunk).is_ok() {
        sent.fetch_add(64 << 10, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn limits_take_any_subset_of_keys_with_units() {
    let all = Limits {
        time: Some(Duration::from_secs(30)),
        bytes: Some(20 * MB),
        memory: Some(1 << 30),
    };
    assert_eq!("time=30s, bytes=20MB,memory=1gb".parse(), Ok(all));
    let time = Some(Duration::from_millis(1500));
    assert_eq!(
        "time=1500ms".parse(),
        Ok(Limits {
            time,
            ..Limits::default()
        })
    );
    assert_eq!("".parse(), Ok(Limits::default()));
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
    let sizes = [20 * MB, 10_700_000, 576_052 * 1024, 512 * 1024].map(|size| written(size, &SIZES));
    assert_eq!(sizes, ["20mb", "10.2mb", "562.6mb", "512kb"]);
    assert_eq!(written(1500, &TIMES), "1500ms");
}

#[test]
fn a_command_past_its_time_limit_stops_with_timeout() {
    let (address, _) = server();
    let session = Session::new();
    run(&session, &["open", "--limit", "time=5s", "about:blank"]).unwrap();
    let started = Instant::now();
    let stuck = run(&session, &["open", &format!("{address}/hang")]).unwrap_err();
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
    assert_eq!(
        run(&session, &["wait", "20000"]).unwrap_err().code,
        Code::Timeout
    );
    assert!(
        waited.elapsed() < Duration::from_secs(10),
        "{:?}",
        waited.elapsed()
    );
    assert_eq!(
        run(&session, &["get", "text", "#out"]).unwrap().text,
        "here"
    );
}

#[test]
fn past_its_byte_limit_a_tab_gets_no_more_from_the_network() {
    let (address, sent) = server();
    let session = Session::new();
    let page = format!("{address}/stream");
    let opened = run(&session, &["open", "--limit", "bytes=3mb", &page]).unwrap();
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
    let read = run(&session, &["get", "text", "#out"]).unwrap();
    assert_eq!(
        read.json.get("limit"),
        None,
        "each command counts its own bytes"
    );
}

/// The cap is far above what an ordinary renderer holds, which is a few hundred MB resident
/// with Chromium's shared files, so the later commands' watches find only the page that grows.
#[test]
fn a_renderer_past_the_memory_limit_is_killed() {
    let session = Session::new();
    let page = data_url(concat!(
        "<p id=out>0</p><script>const kept = []; (function grow() {",
        "kept.push(new Uint8Array(32 << 20).fill(1));",
        "out.textContent = kept.length; setTimeout(grow, 10) })()</script>",
    ));
    run(&session, &["open", "--limit", "memory=1gb", "about:blank"]).unwrap();
    let started = Instant::now();
    let killed = run(&session, &["open", &page])
        .and_then(|_| run(&session, &["wait", "30000"]))
        .unwrap_err();
    assert_eq!(
        (killed.code, killed.ran),
        (Code::Limit, Ran::Maybe),
        "{}",
        killed.message
    );
    assert!(
        killed.message.contains("`--limit memory=1gb`"),
        "{}",
        killed.message
    );
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    let after = run(&session, &["get", "url"]).unwrap();
    assert!(
        after.text.contains(" crashed") && !after.text.contains("held"),
        "{}",
        after.text
    );
    let crashed = after.json["crashed"].as_array().map(Vec::len);
    assert_eq!(
        (&after.json["dialogs"], crashed),
        (&serde_json::Value::Null, Some(1)),
        "{}",
        after.json
    );
}
