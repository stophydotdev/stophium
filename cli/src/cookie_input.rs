//! Cookies as people copy them out of a browser: a JSON list, a Cookie header, or DevTools'
//! "Copy as cURL". Errors name a cookie by its position, never by its value.

use std::iter::Peekable;
use std::str::Chars;

use serde::Deserialize;

use crate::cookies::Cookie;

/// Cookies read from a file, and the address a cURL command sent them to.
pub(crate) type Parsed = (Vec<Cookie>, Option<String>);

#[derive(Deserialize)]
#[serde(untagged)]
enum List {
    Bare(Vec<Cookie>),
    State { cookies: Vec<Cookie> },
}

const UNCLOSED: &str = "the cURL command has an unclosed quote";

/// Reads JSON (a list, or an object with a `cookies` list), a cURL command or a header.
pub(crate) fn parse(text: &str) -> Result<Parsed, String> {
    let text = text.trim();
    if text.starts_with("curl ") {
        return curl(text);
    }
    if !text.starts_with(['[', '{']) {
        return Ok((header(text)?, None));
    }
    let not_cookies = "the JSON is not a list of cookies with a name and value";
    match serde_json::from_str(text).map_err(|_| not_cookies)? {
        List::Bare(cookies) | List::State { cookies } => Ok((cookies, None)),
    }
}

/// What follows `Cookie:` in a header line, or `None` for any other header.
fn after_cookie_name(line: &str) -> Option<&str> {
    let name = line
        .get(..7)
        .filter(|name| name.eq_ignore_ascii_case("cookie:"));
    name.and_then(|_| line.get(7..))
}

/// `name=value; other=value`, with or without a leading `Cookie:`.
fn header(text: &str) -> Result<Vec<Cookie>, String> {
    let text = text.trim();
    let pairs = after_cookie_name(text).unwrap_or(text).split([';', '\n']);
    let pairs = pairs.map(str::trim).filter(|pair| !pair.is_empty());
    let cookies = pairs
        .enumerate()
        .map(|(index, pair)| match pair.split_once('=') {
            Some((name, value)) if !name.trim().is_empty() => {
                Ok(Cookie::new(name.trim(), value.trim()))
            }
            _ => Err(format!("cookie {} is not `name=value`", index + 1)),
        });
    let cookies = cookies.collect::<Result<Vec<_>, _>>()?;
    Some(cookies)
        .filter(|cookies| !cookies.is_empty())
        .ok_or_else(|| "no cookies found".to_owned())
}

fn curl(text: &str) -> Result<Parsed, String> {
    let (mut cookies, mut url) = (Vec::new(), None);
    let words = words(text)?;
    let mut words = words.iter().skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "-b" | "--cookie" => {
                let jar = words.next().ok_or("`-b` has no cookies after it")?;
                let pairs = Some(jar).filter(|jar| jar.contains('='));
                let pairs = pairs.ok_or("`-b` names a cookie file: paste its cookies instead")?;
                cookies.extend(header(pairs)?);
            }
            "-H" | "--header" => {
                let line = words.next().ok_or("`-H` has no header after it")?;
                let sent = after_cookie_name(line).map(header).transpose()?;
                cookies.extend(sent.into_iter().flatten());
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
    Ok((cookies, url))
}

/// Splits a POSIX shell command into words, as bash would: quotes, `$'...'` escapes and
/// backslash-newline continuations, which is what "Copy as cURL (bash)" produces.
fn words(text: &str) -> Result<Vec<String>, String> {
    let (mut words, mut word) = (Vec::new(), None::<String>);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => words.extend(word.take()),
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(next) => word.get_or_insert_default().push(next),
            },
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                quoted(&mut chars, word.get_or_insert_default(), '$')?;
            }
            '\'' | '"' => quoted(&mut chars, word.get_or_insert_default(), c)?,
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Ok(words)
}

/// Reads a word's quoted part up to its closing quote: `'`, `"`, or `$` for `$'...'`.
fn quoted(chars: &mut Peekable<Chars<'_>>, word: &mut String, quote: char) -> Result<(), String> {
    while let Some(c) = chars.next() {
        match (quote, c) {
            ('\'' | '$', '\'') | ('"', '"') => return Ok(()),
            ('"', '\\') if chars.peek().is_some_and(|next| "\"\\$`\n".contains(*next)) => {
                word.extend(chars.next().filter(|next| *next != '\n'));
            }
            ('$', '\\') => word.push(ansi_escape(chars).ok_or(UNCLOSED)?),
            (_, c) => word.push(c),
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
    use super::parse;
    use crate::cookies::Cookie;

    fn pairs(text: &str) -> Vec<(String, String)> {
        let cookies = parse(text).unwrap().0.into_iter();
        cookies.map(|cookie| (cookie.name, cookie.value)).collect()
    }

    #[test]
    fn headers_curl_commands_and_json_read_as_cookies() {
        let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let header = [pair("sid", "abc"), pair("theme", "dark")];
        assert_eq!(pairs("Cookie: sid=abc; theme=dark;\n"), header);
        assert_eq!(pairs("a=b=c"), [pair("a", "b=c")]);
        let chrome = "curl 'https://shop.example/api/me' \\\n  -H 'accept: */*' \\\n  \
            -b $'sid=a\\'b; cart=\\u00e9' \\\n  -H \"user-agent: x\"";
        assert_eq!(pairs(chrome), [pair("sid", "a'b"), pair("cart", "é")]);
        let url = parse(chrome).unwrap().1;
        assert_eq!(url.as_deref(), Some("https://shop.example/api/me"));
        let firefox = "curl 'https://a.example/' -H 'Cookie: one=1; two=2' --compressed";
        assert_eq!(pairs(firefox), [pair("one", "1"), pair("two", "2")]);

        let list = r#"[{"name":"sid","value":"abc","domain":".example.com","httpOnly":true}]"#;
        let mut expected = Cookie::new("sid", "abc");
        expected.domain = Some(".example.com".to_owned());
        expected.http_only = true;
        assert_eq!(parse(list).unwrap(), (vec![expected], None));
        let state = r#"{"cookies":[{"name":"a","value":"1"}],"origins":[]}"#;
        assert_eq!(pairs(state), [pair("a", "1")]);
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
