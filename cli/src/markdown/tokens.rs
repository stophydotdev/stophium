//! Tags and text out of HTML, forgiving of what real pages get wrong.

pub(super) type Attrs = Vec<(String, String)>;

/// One piece of a page. Comments and doctypes never become tokens.
pub(super) enum Token {
    Text(String),
    Open { name: String, attrs: Attrs },
    Close(String),
}

const RAW_TEXT: [&str; 2] = ["script", "style"];

/// Every token of `html`. A self-closing tag is an open and a close. The contents of `script`
/// and `style` are not markup, so they are left out.
pub(super) fn tokenize(html: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let last_close_len = html.rfind('>').map_or(usize::MAX, |at| html.len() - at);
    let mut rest = html;
    while !rest.is_empty() {
        rest = step(rest, last_close_len, &mut tokens);
    }
    tokens
}

/// The value of attribute `name`, or an empty string.
pub(super) fn attr<'a>(attrs: &'a Attrs, name: &str) -> &'a str {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map_or("", |(_, value)| value.as_str())
}

/// Takes one token or one skipped piece off `rest`. A tag needs a `>` after it, so a `<` with
/// fewer than `last_close_len` bytes left is text; that keeps a page of bare `<a` linear.
fn step<'a>(rest: &'a str, last_close_len: usize, tokens: &mut Vec<Token>) -> &'a str {
    let Some(markup) = rest.strip_prefix('<') else {
        let (text, after) = split_before(rest, |c| c == '<');
        tokens.push(Token::Text(decode(text)));
        return after;
    };
    if let Some(comment) = markup.strip_prefix("!--") {
        return skip_past(comment, "-->");
    }
    if markup.starts_with(['!', '?']) {
        return skip_past(markup, ">");
    }
    let parsed = if markup.len() < last_close_len {
        None
    } else {
        tag(markup, tokens)
    };
    parsed.unwrap_or_else(|| {
        tokens.push(Token::Text("<".to_owned()));
        markup
    })
}

fn tag<'a>(markup: &'a str, tokens: &mut Vec<Token>) -> Option<&'a str> {
    if let Some(closing) = markup.strip_prefix('/') {
        let (name, rest) = tag_name(closing)?;
        let (_, after) = rest.split_once('>')?;
        tokens.push(Token::Close(name));
        return Some(after);
    }
    let (name, rest) = tag_name(markup)?;
    let (attrs, self_closing, after) = attributes(rest)?;
    tokens.push(Token::Open {
        name: name.clone(),
        attrs,
    });
    if self_closing {
        tokens.push(Token::Close(name));
    } else if RAW_TEXT.contains(&name.as_str()) {
        return Some(until_close(after, &name));
    }
    Some(after)
}

fn tag_name(text: &str) -> Option<(String, &str)> {
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        .then(|| {
            let (name, rest) = split_before(text, |c| c.is_whitespace() || c == '/' || c == '>');
            (name.to_ascii_lowercase(), rest)
        })
}

fn attributes(mut rest: &str) -> Option<(Attrs, bool, &str)> {
    let mut attrs = Attrs::new();
    loop {
        let (gap, after) = split_before(rest, |c| !(c.is_whitespace() || c == '/'));
        if let Some(end) = after.strip_prefix('>') {
            return Some((attrs, gap.contains('/'), end));
        }
        let (name, after_name) = attribute_name(after)?;
        let (value, after_value) = attribute_value(after_name);
        attrs.push((name.to_ascii_lowercase(), value));
        rest = after_value;
    }
}

fn attribute_name(text: &str) -> Option<(&str, &str)> {
    if text.is_empty() {
        return None;
    }
    let end = text
        .char_indices()
        .skip(1)
        .find(|(_, c)| c.is_whitespace() || matches!(c, '=' | '>' | '/'))
        .map_or(text.len(), |(index, _)| index);
    Some(text.split_at(end))
}

fn attribute_value(text: &str) -> (String, &str) {
    let Some(after) = text.trim_start().strip_prefix('=') else {
        return (String::new(), text);
    };
    let value = after.trim_start();
    if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\''))
        && let Some((inner, rest)) = value.get(1..).and_then(|quoted| quoted.split_once(quote))
    {
        return (decode(inner), rest);
    }
    let (inner, rest) = split_before(value, |c| c.is_whitespace() || c == '>');
    (decode(inner), rest)
}

fn until_close<'a>(rest: &'a str, name: &str) -> &'a str {
    let needle = format!("</{name}");
    let end = rest
        .as_bytes()
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
        .unwrap_or(rest.len());
    rest.get(end..).unwrap_or_default()
}

fn split_before(text: &str, stop: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(stop).unwrap_or(text.len()))
}

fn skip_past<'a>(text: &'a str, end: &str) -> &'a str {
    text.split_once(end).map_or("", |(_, rest)| rest)
}

fn decode(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        decoded.push_str(before);
        if let Some((character, remaining)) = entity(after) {
            decoded.push(character);
            rest = remaining;
        } else {
            decoded.push('&');
            rest = after;
        }
    }
    decoded.push_str(rest);
    decoded
}

fn entity(after: &str) -> Option<(char, &str)> {
    let end = after.bytes().take(10).position(|byte| byte == b';')?;
    let name = after.get(..end)?;
    let rest = after.get(end + 1..)?;
    let character = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        _ => number(name.strip_prefix('#')?)?,
    };
    Some((character, rest))
}

fn number(digits: &str) -> Option<char> {
    let code = match digits.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => digits.parse(),
    };
    char::from_u32(code.ok()?).filter(|&character| character != '\0')
}
