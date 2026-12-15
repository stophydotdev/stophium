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
