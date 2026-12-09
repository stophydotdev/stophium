//! A login site for tests, on a thread of the test process: a form with hidden decoy fields,
//! then a one-time code, then a page only a signed-in visitor sees.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::totp::Totp;

pub(crate) const USERNAME: &str = "ada@example.test";
pub(crate) const PASSWORD: &str = "correct horse";
pub(crate) const SECRET: &str = "JBSWY3DPEHPK3PXP";

/// Decoys come first and match the same selectors as the real fields, so a filler that
/// ignores visibility types into them and the site refuses the login.
const LOGIN_PAGE: &str = r#"<title>sign in</title>
<form method="post" action="/login">
<input name="decoy1" autocomplete="username" style="display:none">
<input name="decoy2" autocomplete="username" style="visibility:hidden">
<input name="decoy3" type="password" autocomplete="current-password" style="position:absolute;left:-9999px">
<input name="email" type="email" autocomplete="username">
<input name="password" type="password" autocomplete="current-password">
<button>Sign in</button></form>"#;

const CODE_PAGE: &str = r#"<title>one-time code</title>
<form method="post" action="/code">
<input name="code" autocomplete="one-time-code" inputmode="numeric">
<button>Verify</button></form>"#;

/// Starts the site and returns its address, such as `http://127.0.0.1:43123`.
pub(crate) fn start() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve(&stream);
        }
    });
    address
}

fn serve(stream: &TcpStream) {
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    while reader.read_line(&mut head).unwrap_or(0) > 2 {}
    let length = header(&head, "content-length").map_or(0, |value| value.parse().unwrap_or(0));
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok();
    let reply = respond(&head, &String::from_utf8_lossy(&body));
    let mut writer = stream;
    writer.write_all(reply.as_bytes()).ok();
}

fn respond(head: &str, body: &str) -> String {
    let mut words = head.split(' ');
    let route = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    let cookies = header(head, "cookie").unwrap_or_default();
    let form = |name| field(body, name);
    let password_ok = form("email") == USERNAME
        && form("password") == PASSWORD
        && ["decoy1", "decoy2", "decoy3"]
            .iter()
            .all(|decoy| form(decoy).is_empty());
    let after_password = cookies.contains("step=code");
    match route {
        ("GET", "/login") => page(LOGIN_PAGE),
        ("POST", "/login") if password_ok => redirect("/code", "step=code; Path=/"),
        ("POST", "/login") => page(&format!("<p>wrong password</p>{LOGIN_PAGE}")),
        ("GET", "/code") if after_password => page(CODE_PAGE),
        ("POST", "/code") if after_password && valid(&form("code")) => {
            redirect("/account", "session=signed-in; Path=/")
        }
        ("GET", "/account") if cookies.contains("session=signed-in") => {
            page("<title>account</title><p>signed in</p>")
        }
        (_, "/code" | "/account") => redirect("/login", "step=none; Path=/"),
        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
    }
}

/// The code for now or for the previous period, as servers allow for clock drift.
fn valid(code: &str) -> bool {
    let totp = Totp::parse(SECRET).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    [now, now - 30].iter().any(|time| totp.code(*time) == code)
}

fn header<'h>(head: &'h str, name: &str) -> Option<&'h str> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// A field of a `application/x-www-form-urlencoded` body, decoded.
fn field(body: &str, name: &str) -> String {
    let raw = body
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_default()
        .replace('+', " ");
    let mut bytes = Vec::new();
    let mut rest = raw.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        let hex = tail.get(..2).and_then(|hex| std::str::from_utf8(hex).ok());
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(decoded) if byte == b'%' => {
                bytes.push(decoded);
                rest = tail.get(2..).unwrap_or_default();
            }
            _ => {
                bytes.push(byte);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn page(html: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    )
}

fn redirect(location: &str, cookie: &str) -> String {
    format!(
        "HTTP/1.1 303 See Other\r\nLocation: {location}\r\nSet-Cookie: {cookie}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}
