//! The output side: finished lines, blank lines between blocks, list and quote prefixes, inline marks.

use std::mem;

/// Nesting past this writes no more indentation or quote marks, and no more inline marks open.
const MAX_DEPTH: usize = 16;

fn quote_prefix(depth: usize) -> String {
    "> ".repeat(depth.min(MAX_DEPTH))
}

/// Inline markup around text.
pub(super) enum Mark {
    Strong,
    Emphasis,
    Code,
    Link(String),
}

impl Mark {
    fn open(&self) -> &'static str {
        match self {
            Self::Strong => "**",
            Self::Emphasis => "_",
            Self::Code => "`",
            Self::Link(_) => "[",
        }
    }

    fn close(&self) -> String {
        match self {
            Self::Link(href) => format!("]({href})"),
            Self::Strong | Self::Emphasis | Self::Code => self.open().to_owned(),
        }
    }
}

struct Span {
    tag: String,
    mark: Mark,
    opened: bool,
    used: bool,
}

/// Lines in progress. Spaces, blank lines, list markers, heading hashes and inline marks are
/// written only once text follows them, so an empty element leaves nothing behind.
#[derive(Default)]
pub(super) struct Lines {
    done: String,
    line: String,
    head: String,
    blank: Option<usize>,
    marker: Option<String>,
    heading: usize,
    quote: usize,
    lists: Vec<Option<usize>>,
    spans: Vec<Span>,
    space: bool,
    cell: bool,
}

impl Lines {
    pub(super) fn finish(mut self) -> String {
        self.end_line(false);
        self.done
    }

    /// Text with its whitespace collapsed to single spaces.
    pub(super) fn text(&mut self, text: &str) {
        self.space |= text.starts_with(char::is_whitespace);
        for (index, word) in text.split_whitespace().enumerate() {
            self.space |= index > 0;
            self.word(word);
        }
        self.space |= text.ends_with(char::is_whitespace);
    }

    /// One unbroken piece of text, after the space or cell gap that precedes it.
    pub(super) fn word(&mut self, word: &str) {
        if self.line.is_empty() {
            self.begin_line();
        } else if self.cell {
            self.line.push_str(" | ");
        } else if self.space {
            self.line.push(' ');
        }
        self.space = false;
        self.cell = false;
        for span in self.spans.iter_mut().filter(|span| !span.opened) {
            self.line.push_str(span.mark.open());
            span.opened = true;
            span.used = true;
        }
        self.line.push_str(word);
    }

    /// Ends the line. With `blank`, the next line follows a blank one.
    pub(super) fn end_line(&mut self, blank: bool) {
        self.finish_line();
        if blank && self.marker.is_none() {
            self.blank = Some(self.blank.map_or(self.quote, |depth| depth.min(self.quote)));
        }
    }

    pub(super) fn line_break(&mut self) {
        self.end_line(self.line.is_empty());
    }

    pub(super) fn cell(&mut self) {
        self.cell = true;
    }

    pub(super) fn rule(&mut self) {
        self.end_line(true);
        self.whole_line("---");
        self.end_line(true);
    }

    /// A fenced block. Its lines keep their whitespace; a leading newline is dropped like a browser does.
    pub(super) fn code_block(&mut self, code: &str) {
        let code = code.strip_prefix('\n').unwrap_or(code).trim_end();
        if code.is_empty() {
            return;
        }
        let fence = if code.contains("```") { "~~~" } else { "```" };
        self.end_line(true);
        self.whole_line(fence);
        for line in code.lines() {
            self.whole_line(line);
        }
        self.whole_line(fence);
        self.end_line(true);
    }

    pub(super) fn open_heading(&mut self, level: usize) {
        self.end_line(true);
        self.heading = level;
    }

    pub(super) fn close_heading(&mut self) {
        self.end_line(true);
        self.heading = 0;
    }

    pub(super) fn open_list(&mut self, ordered: bool) {
        self.end_line(self.lists.is_empty());
        self.lists.push(ordered.then_some(0));
    }

    pub(super) fn close_list(&mut self) {
        self.end_line(false);
        self.marker = None;
        self.lists.pop();
        self.end_line(self.lists.is_empty());
    }

    pub(super) fn open_item(&mut self) {
        self.end_line(false);
        self.marker = Some(match self.lists.last_mut() {
            Some(Some(count)) => {
                *count += 1;
                format!("{count}. ")
            }
            Some(None) | None => "- ".to_owned(),
        });
    }

    pub(super) fn close_item(&mut self) {
        self.end_line(false);
        self.marker = None;
        self.blank = None;
    }

    pub(super) fn open_quote(&mut self) {
        self.end_line(true);
        self.quote += 1;
    }

    pub(super) fn close_quote(&mut self) {
        self.end_line(true);
        self.quote = self.quote.saturating_sub(1);
        self.end_line(true);
    }

    /// Wraps the text that follows, up to the matching `close_span`, in `mark`.
    pub(super) fn open_span(&mut self, tag: &str, mark: Mark) {
        if self.spans.len() < MAX_DEPTH {
            self.spans.push(Span {
                tag: tag.to_owned(),
                mark,
                opened: false,
                used: false,
            });
        }
    }

    /// Closes the innermost span named `tag` and any spans left open inside it. A link that
    /// held no text is written as its address.
    pub(super) fn close_span(&mut self, tag: &str) {
        let Some(position) = self.spans.iter().rposition(|span| span.tag == tag) else {
            return;
        };
        for span in self.spans.split_off(position).into_iter().rev() {
            self.end_span(&span);
        }
    }

    fn end_span(&mut self, span: &Span) {
        if span.opened {
            self.line.push_str(&span.mark.close());
        } else if let Mark::Link(href) = &span.mark
            && !span.used
        {
            self.space = true;
            self.word(href);
            self.space = true;
        }
    }

    fn begin_line(&mut self) {
        if let Some(depth) = self.blank.take()
            && !self.done.is_empty()
        {
            self.done.push_str(quote_prefix(depth).trim_end());
            self.done.push('\n');
        }
        let marker = self.marker.take();
        let indent = self
            .lists
            .len()
            .saturating_sub(usize::from(marker.is_some()));
        self.head = format!(
            "{}{}{}",
            quote_prefix(self.quote),
            "  ".repeat(indent.min(MAX_DEPTH)),
            marker.unwrap_or_default()
        );
        if self.heading > 0 {
            self.head
                .push_str(&"#".repeat(mem::take(&mut self.heading)));
            self.head.push(' ');
        }
    }

    fn finish_line(&mut self) {
        self.space = false;
        self.cell = false;
        if self.line.is_empty() {
            return;
        }
        for span in self.spans.iter_mut().rev().filter(|span| span.opened) {
            self.line.push_str(&span.mark.close());
            span.opened = false;
        }
        self.emit();
    }

    fn whole_line(&mut self, text: &str) {
        self.begin_line();
        self.line.push_str(text);
        self.emit();
    }

    fn emit(&mut self) {
        let line = format!("{}{}", self.head, self.line);
        self.done.push_str(line.trim_end());
        self.done.push('\n');
        self.line.clear();
    }
}
