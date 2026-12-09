//! The page's HTML as Markdown: a simple converter behind one function, so a better one can replace it.

mod html;
#[cfg(test)]
mod tests;

use std::mem;

use html::Token;

const SKIPPED: [&str; 10] = [
    "head", "script", "style", "noscript", "template", "svg", "iframe", "canvas", "title", "select",
];
const BLOCKS: [&str; 15] = [
    "p", "div", "section", "article", "main", "header", "footer", "nav", "aside", "form", "table",
    "figure", "dl", "dt", "dd",
];

/// Nesting past this writes no more indentation or quote marks, and no more inline marks open.
const MAX_DEPTH: usize = 16;

/// `html` as Markdown text: headings, paragraphs, links, lists, emphasis, code and images,
/// without scripts, styles or other markup.
pub(crate) fn markdown(html: &str) -> String {
    let mut converter = Converter::default();
    for token in html::tokenize(html) {
        converter.token(token);
    }
    if let Some(code) = converter.code.take() {
        converter.code_block(&code);
    }
    converter.end_line(false);
    converter.done
}

/// Inline markup around text, up to the tag that closes it. A link that held no text is
/// written as its address.
struct Span {
    tag: String,
    open: &'static str,
    close: String,
    href: Option<String>,
    /// Its opening mark is on the current line.
    opened: bool,
    /// Text was written inside it.
    used: bool,
}

/// Lines in progress. Spaces, blank lines, list markers, heading hashes and inline marks are
/// written only once text follows them, so an empty element leaves nothing behind.
#[derive(Default)]
struct Converter {
    done: String,
    line: String,
    head: String,
    /// A blank line goes before the next one, quoted this deep.
    blank: Option<usize>,
    marker: Option<String>,
    heading: usize,
    quote: usize,
    /// Each open list, with the last number of an ordered one.
    lists: Vec<Option<usize>>,
    spans: Vec<Span>,
    space: bool,
    cell: bool,
    /// The element being skipped, and how many of its kind are open.
    skip: Option<(String, usize)>,
    /// The text of the `<pre>` being read.
    code: Option<String>,
}

impl Converter {
    fn token(&mut self, token: Token) {
        if let Some((name, depth)) = self.skip.take() {
            let depth = match &token {
                Token::Open(open, _) if *open == name => depth + 1,
                Token::Open(open, _) if name == "head" && open == "body" => 0,
                Token::Close(close) if *close == name => depth - 1,
                Token::Open(..) | Token::Close(_) | Token::Text(_) => depth,
            };
            self.skip = (depth > 0).then_some((name, depth));
            return;
        }
        if let Token::Open(name, _) = &token
            && SKIPPED.contains(&name.as_str())
        {
            self.skip = Some((name.clone(), 1));
            return;
        }
        let Some(mut code) = self.code.take() else {
            return match token {
                Token::Text(text) => self.text(&text),
                Token::Open(name, attrs) => self.open(&name, &attrs),
                Token::Close(name) => self.close(&name),
            };
        };
        match token {
            Token::Text(text) => code.push_str(&text),
            Token::Open(name, _) if name == "br" => code.push('\n'),
            Token::Close(name) if name == "pre" => return self.code_block(&code),
            Token::Open(..) | Token::Close(_) => (),
        }
        self.code = Some(code);
    }

    fn open(&mut self, name: &str, attrs: &[(String, String)]) {
        let attr = |key: &str| {
            let found = attrs.iter().find(|(attr, _)| attr == key);
            found.map_or("", |(_, value)| value.trim())
        };
        let (href, src) = (attr("href"), attr("src"));
        let script = href.get(..11);
        let script = script.is_some_and(|scheme| scheme.eq_ignore_ascii_case("javascript:"));
        let alt = attr("alt").split_whitespace().collect::<Vec<_>>().join(" ");
        match name {
            "ul" | "ol" => {
                self.end_line(self.lists.is_empty());
                self.lists.push((name == "ol").then_some(0));
            }
            "li" => self.item(),
            "blockquote" => {
                self.end_line(true);
                self.quote += 1;
            }
            "pre" => self.code = Some(String::new()),
            "hr" => {
                self.end_line(true);
                self.whole_line("---");
                self.end_line(true);
            }
            "br" => self.end_line(self.line.is_empty()),
            "tr" => self.end_line(false),
            "td" | "th" => self.cell = true,
            "strong" | "b" => self.open_span(name, "**", None),
            "em" | "i" => self.open_span(name, "_", None),
            "code" => self.open_span(name, "`", None),
            "a" if !href.is_empty() && !script => self.open_span(name, "[", Some(href)),
            "img" if !alt.is_empty() && !src.is_empty() => self.word(&format!("![{alt}]({src})")),
            _ => self.heading(name, true),
        }
    }

    /// Starts a list item: numbered in an ordered list, else bulleted.
    fn item(&mut self) {
        self.end_line(false);
        let marker = match self.lists.last_mut() {
            Some(Some(count)) => {
                *count += 1;
                format!("{count}. ")
            }
            Some(None) | None => "- ".to_owned(),
        };
        self.marker = Some(marker);
    }

    fn close(&mut self, name: &str) {
        match name {
            "ul" | "ol" => {
                self.end_line(false);
                self.marker = None;
                self.lists.pop();
                self.end_line(self.lists.is_empty());
            }
            "li" => {
                self.end_line(false);
                self.marker = None;
                self.blank = None;
            }
            "blockquote" => {
                self.end_line(true);
                self.quote = self.quote.saturating_sub(1);
                self.end_line(true);
            }
            "tr" => self.end_line(false),
            "strong" | "b" | "em" | "i" | "code" | "a" => {
                let at = self.spans.iter().rposition(|span| span.tag == name);
                let closed = self.spans.split_off(at.unwrap_or(self.spans.len()));
                closed
                    .into_iter()
                    .rev()
                    .for_each(|span| self.end_span(span));
            }
            _ => self.heading(name, false),
        }
    }

    /// Opens or closes a heading, or ends the line at a block's edge.
    fn heading(&mut self, name: &str, open: bool) {
        let level = name
            .strip_prefix('h')
            .and_then(|level| level.parse().ok())
            .filter(|level| (1..=6).contains(level));
        if level.is_some() || BLOCKS.contains(&name) {
            self.end_line(true);
        }
        self.heading = match level {
            Some(level) if open => level,
            Some(_) => 0,
            None => self.heading,
        };
    }

    /// Opens inline markup around the text that follows, up to the tag that closes it: `mark`
    /// on both sides, or a link to `href`.
    fn open_span(&mut self, tag: &str, mark: &'static str, href: Option<&str>) {
        let close = href.map_or_else(|| mark.to_owned(), |href| format!("]({href})"));
        if self.spans.len() < MAX_DEPTH {
            self.spans.push(Span {
                tag: tag.to_owned(),
                open: mark,
                close,
                href: href.map(str::to_owned),
                opened: false,
                used: false,
            });
        }
    }

    fn end_span(&mut self, span: Span) {
        if span.opened {
            self.line.push_str(&span.close);
        } else if let Some(href) = span.href.filter(|_| !span.used) {
            self.space = true;
            self.word(&href);
            self.space = true;
        }
    }

    /// Text with its whitespace collapsed to single spaces.
    fn text(&mut self, text: &str) {
        self.space |= text.starts_with(char::is_whitespace);
        for (index, word) in text.split_whitespace().enumerate() {
            self.space |= index > 0;
            self.word(word);
        }
        self.space |= text.ends_with(char::is_whitespace);
    }

    /// One unbroken piece of text, after the space or cell gap that precedes it.
    fn word(&mut self, word: &str) {
        if self.line.is_empty() {
            self.begin_line();
        } else if self.cell {
            self.line.push_str(" | ");
        } else if self.space {
            self.line.push(' ');
        }
        (self.space, self.cell) = (false, false);
        for span in self.spans.iter_mut().filter(|span| !span.opened) {
            self.line.push_str(span.open);
            (span.opened, span.used) = (true, true);
        }
        self.line.push_str(word);
    }

    /// Ends the line. With `blank`, the next line follows a blank one.
    fn end_line(&mut self, blank: bool) {
        (self.space, self.cell) = (false, false);
        if blank && self.marker.is_none() {
            self.blank = Some(self.blank.map_or(self.quote, |depth| depth.min(self.quote)));
        }
        if self.line.is_empty() {
            return;
        }
        for span in self.spans.iter_mut().rev().filter(|span| span.opened) {
            self.line.push_str(&span.close);
            span.opened = false;
        }
        self.emit();
    }

    /// A fenced block. Its lines keep their whitespace; a leading newline is dropped like a browser does.
    fn code_block(&mut self, code: &str) {
        let code = code.strip_prefix('\n').unwrap_or(code).trim_end();
        if code.is_empty() {
            return;
        }
        let fence = if code.contains("```") { "~~~" } else { "```" };
        self.end_line(true);
        self.whole_line(fence);
        code.lines().for_each(|line| self.whole_line(line));
        self.whole_line(fence);
        self.end_line(true);
    }

    fn begin_line(&mut self) {
        let quote = |depth: usize| "> ".repeat(depth.min(MAX_DEPTH));
        if let Some(depth) = self.blank.take()
            && !self.done.is_empty()
        {
            self.done.push_str(quote(depth).trim_end());
            self.done.push('\n');
        }
        let marker = self.marker.take();
        let indent = self
            .lists
            .len()
            .saturating_sub(usize::from(marker.is_some()));
        let level = mem::take(&mut self.heading);
        let hashes = if level > 0 {
            format!("{} ", "#".repeat(level))
        } else {
            String::new()
        };
        self.head = format!(
            "{}{}{}{hashes}",
            quote(self.quote),
            "  ".repeat(indent.min(MAX_DEPTH)),
            marker.unwrap_or_default()
        );
    }

    fn whole_line(&mut self, text: &str) {
        self.begin_line();
        self.line.push_str(text);
        self.emit();
    }

    fn emit(&mut self) {
        let line = format!("{}{}", self.head, mem::take(&mut self.line));
        self.done.push_str(line.trim_end());
        self.done.push('\n');
    }
}
