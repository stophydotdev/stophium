//! Bot challenges: telling a vendor's challenge page from the page a site meant to send. This
//! crate detects challenges and never solves them.
//!
//! The JSON tables list the signs that give each vendor's challenge away, and each entry cites
//! its source; the pull request that adds an entry cites it. A caller with a browser hands in
//! what it reads from the document; a caller with only a response hands in the status, headers
//! and HTML. Either way the first entry whose signs all show names the challenge, so the most
//! telling entries come first. A `block` is a refusal without a challenge page the table
//! knows, and a `rate-limit` is a refusal to serve for now.
//!
//! The HTML signs are substrings of the lower-cased page with whitespace collapsed, read from
//! its two ends when it is long. They approximate the patterns of the is-antibot project, whose
//! provider list the wording tables draw on (MIT, Copyright 2025 Microlink).

mod html;
#[cfg(test)]
mod tests;

use std::cell::OnceCell;
use std::sync::LazyLock;

use serde::Deserialize;

/// The vendor of entries that only a guess names, such as wording on a thin page.
const GENERIC: &str = "generic";
/// A page shorter than this many words is judged by its title as well.
const HEADLINE_WORDS: usize = 50;
/// A page this short is judged by all its text.
const TEXT_WORDS: usize = 25;

/// One challenge: the signs that must all show when it is there. An entry names the inputs it
/// reads by the fields it sets.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The vendor's lower-case name, or `generic` when only a guess names it.
    pub vendor: String,
    /// What the vendor shows: `challenge`, `captcha`, `block`, `rate-limit` or a finer kind.
    pub kind: String,
    /// Where the vendor or a public writeup describes the signs.
    pub source: String,
    /// The statuses the document must have come with; any when empty. 0 is an unknown status.
    #[serde(default)]
    pub status: Vec<u16>,
    /// A header of the response, by lower-case name, whose lower-case value holds this text.
    pub header: Option<(String, String)>,
    /// A cookie whose name starts with this text.
    pub cookie: Option<String>,
    /// An element in the document that matches this CSS selector.
    pub element: Option<String>,
    /// The document's whole title, ignoring case.
    pub title: Option<String>,
    /// Lower-case text, any of which the markup holds.
    #[serde(default)]
    pub html: Vec<String>,
    /// Lower-case text, none of which the markup may hold.
    #[serde(default)]
    pub html_not: Vec<String>,
    /// Lower-case phrases, any of which a thin page's title or text holds.
    #[serde(default)]
    pub text: Vec<String>,
    /// The HTML must be shorter than this many bytes.
    pub max_bytes: Option<usize>,
    /// The page must show at most this many words.
    pub max_words: Option<usize>,
}

/// What a page shows: the parts the caller has, and none it lacks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Page<'a> {
    /// The status the document came with, or 0 when unknown.
    pub status: u16,
    /// The headers of the response, as name and value pairs.
    pub headers: &'a [(&'a str, &'a str)],
    /// The names of the cookies the page can read; `None` before they are read.
    pub cookies: Option<&'a [&'a str]>,
    /// The title; read from the HTML when empty.
    pub title: &'a str,
    /// The HTML of the document, when the caller has it.
    pub html: Option<&'a str>,
    /// The selectors of [`selectors`] that match the document; `None` before it is read.
    pub dom: Option<&'a [&'a str]>,
}

/// Which entries may name a challenge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Only the entries that name a vendor.
    Vendors,
    /// Also the vendor-less entries: a status or wording alone, for a fetch with no browser to
    /// confirm it.
    Heuristics,
}

/// Every entry, the most telling first.
#[must_use]
pub fn table() -> &'static [Entry] {
    static TABLE: LazyLock<Vec<Entry>> = LazyLock::new(|| {
        let parts = [
            include_str!("challenge/markers.json"),
            include_str!("challenge/pages.json"),
            include_str!("challenge/wording.json"),
        ];
        let parse = |part| serde_json::from_str::<Vec<Entry>>(part).unwrap_or_default();
        parts.into_iter().flat_map(parse).collect()
    });
    &TABLE
}

/// The selectors a caller with a DOM checks the document against, for [`Page::dom`].
#[must_use]
pub fn selectors() -> Vec<&'static str> {
    table()
        .iter()
        .filter_map(|entry| entry.element.as_deref())
        .collect()
}

/// The first entry whose signs all show. A cookie or element sign shows only when the page's
/// cookies or `dom` were read and hold it.
#[must_use]
pub fn detect(page: &Page<'_>, scope: Scope) -> Option<&'static Entry> {
    find(page, scope, false)
}

/// Whether some entry may show once the page's cookies and `dom` are read, judged from the rest
/// alone.
#[must_use]
pub fn possible(page: &Page<'_>, scope: Scope) -> bool {
    find(page, scope, true).is_some()
}

fn find(page: &Page<'_>, scope: Scope, unread_may_show: bool) -> Option<&'static Entry> {
    let read = Read {
        page,
        seen: OnceCell::new(),
    };
    let allowed = |entry: &&Entry| scope == Scope::Heuristics || entry.vendor != GENERIC;
    table()
        .iter()
        .filter(allowed)
        .find(|entry| entry.shows(&read, unread_may_show))
}

struct Read<'a> {
    page: &'a Page<'a>,
    seen: OnceCell<Option<html::Seen>>,
}

impl Read<'_> {
    fn seen(&self) -> Option<&html::Seen> {
        let seen = self
            .seen
            .get_or_init(|| self.page.html.map(html::Seen::new));
        seen.as_ref()
    }

    fn title(&self) -> String {
        match (self.page.title.trim(), self.seen()) {
            ("", Some(seen)) => seen.title.clone(),
            (title, _) => html::squeeze(&title.to_lowercase()),
        }
    }
}

impl Entry {
    /// The inputs the entry reads: `status`, `header`, `cookie`, `element`, `title`, `html`
    /// or `text`.
    #[must_use]
    pub fn inputs(&self) -> Vec<&'static str> {
        let used = [
            (!self.status.is_empty(), "status"),
            (self.header.is_some(), "header"),
            (self.cookie.is_some(), "cookie"),
            (self.element.is_some(), "element"),
            (self.title.is_some(), "title"),
            (!self.html.is_empty() || !self.html_not.is_empty(), "html"),
            (!self.text.is_empty(), "text"),
        ];
        used.into_iter()
            .filter_map(|(set, name)| set.then_some(name))
            .collect()
    }

    fn shows(&self, read: &Read<'_>, unread_may_show: bool) -> bool {
        let page = read.page;
        let status = self.status.is_empty() || self.status.contains(&page.status);
        let header = |(name, text): &(String, String)| {
            let sent = page
                .headers
                .iter()
                .filter(|(sent, _)| sent.eq_ignore_ascii_case(name));
            sent.into_iter()
                .any(|(_, value)| value.to_lowercase().contains(text.as_str()))
        };
        let cookie = |prefix: &String| match page.cookies {
            Some(names) => names.iter().any(|name| name.starts_with(prefix.as_str())),
            None => unread_may_show,
        };
        let element = |selector: &String| match page.dom {
            Some(matched) => matched.contains(&selector.as_str()),
            None => unread_may_show,
        };
        let title = |title: &String| read.title() == title.to_lowercase();
        status
            && self.header.as_ref().is_none_or(header)
            && self.cookie.as_ref().is_none_or(cookie)
            && self.element.as_ref().is_none_or(element)
            && self.title.as_ref().is_none_or(title)
            && self.in_html(read)
    }

    fn in_html(&self, read: &Read<'_>) -> bool {
        let needs = !self.html.is_empty() || !self.html_not.is_empty() || !self.text.is_empty();
        if !needs {
            return true;
        }
        let Some(seen) = read.seen() else {
            return false;
        };
        let holds = |texts: &[String], haystack: &str| texts.iter().any(|t| haystack.contains(t));
        self.max_bytes.is_none_or(|most| seen.bytes < most)
            && self.max_words.is_none_or(|most| seen.words <= most)
            && (self.html.is_empty() || holds(&self.html, &seen.markup))
            && !holds(&self.html_not, &seen.markup)
            && (self.text.is_empty() || self.thin_text(read, seen))
    }

    fn thin_text(&self, read: &Read<'_>, seen: &html::Seen) -> bool {
        let by_title =
            seen.words < HEADLINE_WORDS && self.text.iter().any(|t| read.title().contains(t));
        by_title || seen.words <= TEXT_WORDS && self.text.iter().any(|t| seen.text.contains(t))
    }
}
