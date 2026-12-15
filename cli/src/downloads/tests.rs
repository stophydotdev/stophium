use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use super::{collect, saving};
use crate::allow::Capability;
use crate::testing::{self, Session, run};

const PAGE: &str = "<a id=get href=/file>get</a>";
const FILE: &[u8] = b"downloaded bytes";

#[test]
fn a_clicked_download_lands_in_the_working_directory_with_a_safe_name() {
    let address = testing::listen(|mut stream| {
        let mut request = String::new();
        BufReader::new(&stream).read_line(&mut request).ok();
        let (head, kind, body) = if request.contains("/file") {
            let disposition = "Content-Disposition: attachment; filename=\"a&b report.txt\"";
            (disposition, "application/octet-stream", FILE)
        } else {
            ("X-Page: 1", "text/html", PAGE.as_bytes())
        };
        let reply = format!(
            "HTTP/1.1 200 OK\r\n{head}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(reply.as_bytes()).ok();
        stream.write_all(body).ok();
    });
    let session = Session::allowing(&[Capability::Downloads], &format!("http://{address}/"));
    run(&session.context, &["click", "#get"]).unwrap();
    let out = session.dir.join("out");
    fs::create_dir_all(&out).unwrap();
    let context = session.command();
    let wait = Duration::from_secs(20);
    let output = saving(&context, Duration::ZERO, || collect(&context, wait, &out)).unwrap();
    assert_eq!(output.json["running"], 0, "{}", output.text);
    assert_eq!(output.json["downloads"][0]["name"], "a_b report.txt");
    assert_eq!(output.json["downloads"][0]["size"], FILE.len());
    assert_eq!(fs::read(out.join("a_b report.txt")).unwrap(), FILE);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    let again = collect(&context, Duration::ZERO, &out).unwrap();
    assert_eq!(again.text, "no downloads");
}

#[test]
fn opening_a_page_saves_its_automatic_download_in_the_chosen_context() {
    let session = Session::allowing(&[Capability::Downloads], "about:blank");
    run(&session.context, &["context", "new", "reports"]).unwrap();
    let mut context = session.command();
    context.within = Some("reports".into());
    let html = "<a id=get download=report.txt href='data:text/plain,report'>get</a><script>document.getElementById('get').click()</script>";
    testing::open(&context, html);
    let out = session.dir.join("out");
    fs::create_dir_all(&out).unwrap();
    let other = collect(&session.context, Duration::ZERO, &out).unwrap();
    assert_eq!(other.text, "no downloads");
    let result = collect(&context, Duration::from_secs(2), &out).unwrap();
    assert_eq!(
        result.json["downloads"][0]["name"], "report.txt",
        "{}",
        result.text
    );
    assert_eq!(fs::read(out.join("report.txt")).unwrap(), b"report");
}

#[test]
fn collection_reports_an_oversized_file_once() {
    let session = Session::new();
    let folders = super::Folders::of(&session.context).unwrap();
    let file = folders.saving.join("0b3f6c1e-8d2a-4f5b-9c7e-1a2b3c4d5e6f");
    fs::File::create(file)
        .unwrap()
        .set_len(stophium_core::downloads::FILE_BYTES + 1)
        .unwrap();
    let result = collect(&session.context, Duration::MAX, &session.dir).unwrap();
    assert_eq!(result.json["dropped"], 1);
    assert!(result.text.contains("1 dropped"));
    let again = collect(&session.context, Duration::ZERO, &session.dir).unwrap();
    assert_eq!(again.json["dropped"], 0);
}
