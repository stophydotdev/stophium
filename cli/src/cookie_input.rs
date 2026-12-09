//! Cookies as people copy them out of a browser: a JSON list, a Cookie header, or DevTools'
//! "Copy as cURL". Errors name a cookie by its position, never by its value.

use std::iter::Peekable;
use std::str::Chars;

use serde::Deserialize;

use crate::cookies::Cookie;

/// Cookies read from a file, and the address a cURL command sent them to.
#[derive(Debug, PartialEq)]
pub(crate) struct Parsed {
    pub(crate) cookies: Vec<Cookie>,
    pub(crate) url: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum List {
    Bare(Vec<Cookie>),
    State { cookies: Vec<Cookie> },
}

/// Reads JSON (a list, or an object with a `cookies` list), a cURL command or a header.
pub(crate) fn parse(text: &str) -> Result<Parsed, String> {
    let text = text.trim();
    if text.starts_with(['[', '{']) {
        let list = serde_json::from_str::<List>(text)
            .map_err(|_| "the JSON is not a list of cookies with a name and value".to_owned())?;
        let (List::Bare(cookies) | List::State { cookies }) = list;
        return Ok(Parsed { cookies, url: None });
    }
    if text.starts_with("curl ") {
        return curl(text);
    }
    Ok(Parsed {
        cookies: header(text)?,
        url: None,
    })
}

/// What follows `Cookie:` in a header line, or `None` for any other header.
fn after_cookie_name(line: &str) -> Option<&str> {
    let name = "cookie:";
    line.get(..name.len())
        .filter(|start| start.eq_ignore_ascii_case(name))
        .and_then(|_| line.get(name.len()..))
}

/// `name=value; other=value`, with or without a leading `Cookie:`.
pub(crate) fn header(text: &str) -> Result<Vec<Cookie>, String> {
    let text = text.trim();
    let text = after_cookie_name(text).unwrap_or(text);
    let cookies: Vec<Cookie> = text
        .split([';', '\n'])
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
        .enumerate()
        .map(|(index, pair)| match pair.split_once('=') {
            Some((name, value)) if !name.trim().is_empty() => {
                Ok(Cookie::new(name.trim(), value.trim()))
            }
            _ => Err(format!("cookie {} is not `name=value`", index + 1)),
        })
        .collect::<Result<_, _>>()?;
    if cookies.is_empty() {
        return Err("no cookies found".to_owned());
    }
    Ok(cookies)
}

fn curl(text: &str) -> Result<Parsed, String> {
    let words = words(text)?;
    let mut url = None;
    let mut cookies = Vec::new();
    let mut words = words.iter().skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "-b" | "--cookie" => {
                let jar = words.next().ok_or("`-b` has no cookies after it")?;
                let pairs = Some(jar.as_str()).filter(|jar| jar.contains('='));
                let pairs = pairs.ok_or("`-b` names a cookie file: paste its cookies instead")?;
                cookies.extend(header(pairs)?);
            }
            "-H" | "--header" => {
                let line = words.next().ok_or("`-H` has no header after it")?;
                cookies.extend(
                    after_cookie_name(line)
                        .map(header)
                        .transpose()?
                        .into_iter()
                        .flatten(),
                );
            }
            "--url" => url = words.next().cloned(),
            address if address.starts_with("http://") || address.starts_with("https://") => {
                url.get_or_insert_with(|| address.to_owned());
            }
            _ => {}
        }
    }
    if cookies.is_empty() {
        return Err("the cURL command sends no cookies".to_owned());
    }
    Ok(Parsed { cookies, url })
}

/// Splits a POSIX shell command into words, as bash would: quotes, `$'...'` escapes and
/// backslash-newline continuations, which is what "Copy as cURL (bash)" produces.
fn words(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => words.extend(word.take()),
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(next) => word.get_or_insert_default().push(next),
            },
            '\'' => single_quoted(&mut chars, word.get_or_insert_default())?,
            '"' => double_quoted(&mut chars, word.get_or_insert_default())?,
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                ansi_quoted(&mut chars, word.get_or_insert_default())?;
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Ok(words)
}

const UNCLOSED: &str = "the cURL command has an unclosed quote";

fn single_quoted(chars: &mut Peekable<Chars<'_>>, word: &mut String) -> Result<(), String> {
    for c in chars.by_ref() {
        if c == '\'' {
            return Ok(());
        }
        word.push(c);
    }
    Err(UNCLOSED.to_owned())
}

fn double_quoted(chars: &mut Peekable<Chars<'_>>, word: &mut String) -> Result<(), String> {
    while let Some(c) = chars.next() {
        match c {
            '"' => return Ok(()),
            '\\' if chars.peek().is_some_and(|next| "\"\\$`\n".contains(*next)) => {
                word.extend(chars.next().filter(|next| *next != '\n'));
            }
            c => word.push(c),
        }
    }
    Err(UNCLOSED.to_owned())
}

fn ansi_quoted(chars: &mut Peekable<Chars<'_>>, word: &mut String) -> Result<(), String> {
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            ('\'', false) => return Ok(()),
            (_, true) => word.push(ansi_escape(chars).ok_or(UNCLOSED)?),
            (c, false) => word.push(c),
        }
    }
    Err(UNCLOSED.to_owned())
}

fn ansi_escape(chars: &mut Peekable<Chars<'_>>) -> Option<char> {
    let digits = match chars.next()? {
        'x' => 2,
        'u' => 4,
        'n' => return Some('\n'),
        'r' => return Some('\r'),
        't' => return Some('\t'),
        other => return Some(other),
    };
    let code: String = chars.take(digits).collect();
    u32::from_str_radix(&code, 16).ok().and_then(char::from_u32)
}

#[cfg(test)]
mod tests {
    use super::{Parsed, parse};
    use crate::cookies::Cookie;

    fn names(parsed: &Parsed) -> Vec<(&str, &str)> {
        parsed
            .cookies
            .iter()
            .map(|cookie| (cookie.name.as_str(), cookie.value.as_str()))
            .collect()
    }

    #[test]
    fn a_header_with_or_without_its_name() {
        let parsed = parse("Cookie: sid=abc; theme=dark;\n").unwrap();
        assert_eq!(names(&parsed), [("sid", "abc"), ("theme", "dark")]);
        assert_eq!(parse("a=b=c").unwrap().cookies[0].value, "b=c");
    }

    #[test]
    fn copy_as_curl_from_chrome_and_firefox() {
        let chrome = "curl 'https://shop.example/api/me' \\\n  -H 'accept: */*' \\\n  -b $'sid=a\\'b; cart=\\u00e9' \\\n  -H \"user-agent: x\"";
        let parsed = parse(chrome).unwrap();
        assert_eq!(names(&parsed), [("sid", "a'b"), ("cart", "é")]);
        assert_eq!(parsed.url.as_deref(), Some("https://shop.example/api/me"));
        let firefox = "curl 'https://a.example/' -H 'Cookie: one=1; two=2' --compressed";
        assert_eq!(
            names(&parse(firefox).unwrap()),
            [("one", "1"), ("two", "2")]
        );
    }

    #[test]
    fn json_lists_and_state_files() {
        let list = r#"[{"name":"sid","value":"abc","domain":".example.com","httpOnly":true}]"#;
        let parsed = parse(list).unwrap();
        assert_eq!(
            parsed.cookies[0],
            Cookie {
                domain: Some(".example.com".to_owned()),
                http_only: true,
                ..Cookie::new("sid", "abc")
            }
        );
        let state = r#"{"cookies":[{"name":"a","value":"1"}],"origins":[]}"#;
        assert_eq!(names(&parse(state).unwrap()), [("a", "1")]);
    }

    #[test]
    fn errors_never_echo_a_cookie_value() {
        for (input, secret) in [
            ("sid=s3cret; s3cret-too", "s3cret"),
            (r#"[{"name":"sid","value":12345678}]"#, "12345678"),
            ("curl 'https://a.example/' -b 's3cret=1; x", "s3cret"),
            ("curl 'https://a.example/' -b s3cret.txt", "s3cret"),
        ] {
            let error = parse(input).unwrap_err();
            assert!(!error.contains(secret), "{error}");
        }
    }
}
