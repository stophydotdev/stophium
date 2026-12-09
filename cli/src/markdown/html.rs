//! Tags and text out of HTML, forgiving of what real pages get wrong.

/// One piece of a page: text, a tag that opens with its attributes, or one that closes.
/// Comments and doctypes never become tokens.
pub(super) enum Token {
    Text(String),
    Open(String, Vec<(String, String)>),
    Close(String),
}

/// Every token of `html`. A self-closing tag is an open and a close. The contents of `script`
/// and `style` are not markup, so they are left out. A tag needs a `>` after it, so a `<`
/// with fewer bytes left than follow the last `>` is text; that keeps a page of bare `<a`
/// linear.
pub(super) fn tokenize(html: &str) -> Vec<Token> {
    let last = html.rfind('>').map_or(usize::MAX, |at| html.len() - at);
    let mut tokens = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        let Some(markup) = rest.strip_prefix('<') else {
            let (text, after) = split_before(rest, |c| c == '<');
            tokens.push(Token::Text(decode(text)));
            rest = after;
            continue;
        };
        rest = if let Some(comment) = markup.strip_prefix("!--") {
            skip_past(comment, "-->")
        } else if markup.starts_with(['!', '?']) {
            skip_past(markup, ">")
        } else if let Some(after) = (markup.len() >= last)
            .then(|| tag(markup, &mut tokens))
            .flatten()
        {
            after
        } else {
            tokens.push(Token::Text("<".to_owned()));
            markup
        };
    }
    tokens
}

fn tag<'a>(markup: &'a str, tokens: &mut Vec<Token>) -> Option<&'a str> {
    if let Some(closing) = markup.strip_prefix('/') {
        let (name, rest) = tag_name(closing)?;
        let (_, after) = rest.split_once('>')?;
        tokens.push(Token::Close(name));
        return Some(after);
    }
    let (name, mut rest) = tag_name(markup)?;
    let mut attrs = Vec::new();
    let (closed, end) = loop {
        let (gap, after) = split_before(rest, |c| !(c.is_whitespace() || c == '/'));
        if let Some(end) = after.strip_prefix('>') {
            break (gap.contains('/'), end);
        }
        let (key, value, after) = attribute(after)?;
        attrs.push((key.to_ascii_lowercase(), value));
        rest = after;
    };
    tokens.push(Token::Open(name.clone(), attrs));
    if closed {
        tokens.push(Token::Close(name));
        return Some(end);
    }
    if name != "script" && name != "style" {
        return Some(end);
    }
    let close = format!("</{name}");
    let mut windows = end.as_bytes().windows(close.len());
    let at = windows.position(|window| window.eq_ignore_ascii_case(close.as_bytes()));
    end.get(at.unwrap_or(end.len())..)
}

fn tag_name(text: &str) -> Option<(String, &str)> {
    let (name, rest) = split_before(text, |c| c.is_whitespace() || c == '/' || c == '>');
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        .then(|| (name.to_ascii_lowercase(), rest))
}

/// One attribute's name and value, quoted or not, and what follows it.
fn attribute(text: &str) -> Option<(&str, String, &str)> {
    let end = text
        .char_indices()
        .skip(1)
        .find(|(_, c)| c.is_whitespace() || matches!(c, '=' | '>' | '/'));
    let (name, rest) = text.split_at(end.map_or(text.len(), |(index, _)| index));
    if name.is_empty() {
        return None;
    }
    let Some(value) = rest.trim_start().strip_prefix('=').map(str::trim_start) else {
        return Some((name, String::new(), rest));
    };
    if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\''))
        && let Some((inner, after)) = value.get(1..).and_then(|quoted| quoted.split_once(quote))
    {
        return Some((name, decode(inner), after));
    }
    let (inner, after) = split_before(value, |c| c.is_whitespace() || c == '>');
    Some((name, decode(inner), after))
}

fn split_before(text: &str, stop: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(stop).unwrap_or(text.len()))
}

fn skip_past<'a>(text: &'a str, end: &str) -> &'a str {
    text.split_once(end).map_or("", |(_, rest)| rest)
}

/// `text` with its character references decoded: the few named ones pages escape with, and
/// numeric ones. Others stay as they are.
fn decode(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        decoded.push_str(before);
        let (character, remaining) = entity(after).unwrap_or(('&', after));
        decoded.push(character);
        rest = remaining;
    }
    decoded + rest
}

fn entity(after: &str) -> Option<(char, &str)> {
    let end = after.bytes().take(10).position(|byte| byte == b';')?;
    let (name, rest) = (after.get(..end)?, after.get(end + 1..)?);
    let named = [
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("apos", '\''),
        ("nbsp", ' '),
    ];
    if let Some((_, character)) = named.iter().find(|(known, _)| *known == name) {
        return Some((*character, rest));
    }
    let digits = name.strip_prefix('#')?;
    let code = digits
        .strip_prefix(['x', 'X'])
        .map_or_else(|| digits.parse(), |hex| u32::from_str_radix(hex, 16));
    Some((
        char::from_u32(code.ok()?).filter(|&character| character != '\0')?,
        rest,
    ))
}
