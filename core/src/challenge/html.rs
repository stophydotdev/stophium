//! What a page's HTML shows without a DOM: its markup, its title and the words it displays.

/// A page whose HTML is longer is read from its two ends alone.
const WHOLE: usize = 64 * 1024;
const EDGE: usize = 16 * 1024;
/// How much of the HTML is read for its title and words.
const SCAN: usize = 256 * 1024;
/// Elements whose content a visitor does not read.
const HIDDEN: [&str; 5] = ["script", "style", "noscript", "svg", "template"];

/// A page's HTML, lower-cased with runs of whitespace as one space.
pub(super) struct Seen {
    pub(super) bytes: usize,
    /// The markup, or its two ends when the page is long.
    pub(super) markup: String,
    /// The text a visitor reads.
    pub(super) text: String,
    pub(super) words: usize,
    /// The `<title>`, which the caller may not have read.
    pub(super) title: String,
}

impl Seen {
    pub(super) fn new(html: &str) -> Self {
        let lower = html.to_lowercase();
        let scanned = head(&lower, SCAN);
        let markup = if lower.len() > WHOLE {
            let tail = lower.ceil_char_boundary(lower.len() - EDGE);
            let tail = lower.get(tail..).unwrap_or_default();
            squeeze(&format!("{} {tail}", head(&lower, EDGE)))
        } else {
            squeeze(&lower)
        };
        let text = squeeze(&visible(scanned));
        Self {
            bytes: html.len(),
            markup,
            words: text.split_whitespace().count(),
            text,
            title: squeeze(&title(scanned)),
        }
    }
}

pub(super) fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn head(text: &str, end: usize) -> &str {
    text.get(..text.floor_char_boundary(end)).unwrap_or(text)
}

fn title(lower: &str) -> String {
    let inside = lower
        .split_once("<title")
        .and_then(|(_, rest)| rest.split_once('>'));
    let inside = inside.and_then(|(_, rest)| rest.split_once("</title"));
    inside.map_or_default(|(title, _)| title.to_owned())
}

fn visible(lower: &str) -> String {
    let mut text = String::new();
    let mut rest = lower;
    while let Some((before, tag)) = rest.split_once('<') {
        text.push_str(before);
        text.push(' ');
        let Some((inside, after)) = tag.split_once('>') else {
            return text;
        };
        rest = after;
        let mut name = inside.split(|at: char| at.is_whitespace() || at == '/');
        let name = name.find(|part| !part.is_empty());
        if let Some(name) = name.filter(|name| !inside.starts_with('/') && HIDDEN.contains(name)) {
            let from = rest.find(&format!("</{name}"));
            let closed = from
                .and_then(|at| rest.get(at..))
                .and_then(|from| from.split_once('>'));
            rest = closed.map_or("", |(_, tail)| tail);
        }
    }
    text.push_str(rest);
    text
}
