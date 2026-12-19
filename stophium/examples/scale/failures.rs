//! Why reads and sessions failed: each failure in full on stderr, and counted by cause in the
//! table row.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::io::{self, Write};

/// Writes `failure` to stderr and returns its cause: its code and its message up to the first
/// detail that differs between failures, such as an address or a count.
pub(crate) fn cause(failure: &stophium::Error) -> String {
    let text = failure.to_string();
    writeln!(io::stderr().lock(), "failed: {text}").ok();
    let first = text.lines().next().unwrap_or_default();
    let message = first.split_once(": ").map_or(first, |(_, message)| message);
    let words: Vec<&str> = message
        .split_whitespace()
        .take_while(|word| !word.contains(|c: char| c.is_ascii_digit() || c == '/'))
        .take(12)
        .collect();
    format!(
        "{}: {}",
        failure.code(),
        words.join(" ").trim_end_matches(':')
    )
}

/// Causes counted, the commonest first, as `3× cause; 1× other`.
pub(crate) fn counted<'cause>(causes: impl Iterator<Item = &'cause str>) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for cause in causes {
        *counts.entry(cause).or_default() += 1;
    }
    let mut counts: Vec<(&str, usize)> = counts.into_iter().collect();
    counts.sort_by_key(|(_, count)| Reverse(*count));
    let counts: Vec<String> = counts
        .iter()
        .map(|(cause, count)| format!("{count}× {cause}"))
        .collect();
    counts.join("; ")
}
