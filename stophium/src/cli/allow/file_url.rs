use url::Url;

/// Whether Chromium would load `url` as a `file:` page, directly or through any number of
/// `view-source:` wrappers. Chromium parses URLs by the WHATWG URL standard: it drops every
/// ASCII tab and newline, trims leading and trailing C0 controls and spaces, and lowercases the
/// scheme, so the check must see the URL the same way.
pub(super) fn opens_files(url: &str) -> bool {
    let mut rest: String = url
        .chars()
        .filter(|ch| !matches!(ch, '\t' | '\n' | '\r'))
        .collect();
    loop {
        let trimmed = rest.trim_matches(|ch: char| ch <= ' ');
        let scheme = Url::parse(trimmed).map_or_else(
            |_| written_scheme(trimmed),
            |parsed| Some(parsed.scheme().to_owned()),
        );
        match (scheme.as_deref(), trimmed.split_once(':')) {
            (Some("file"), _) => return true,
            (Some("view-source"), Some((_, inner))) => rest = inner.to_owned(),
            _ => return false,
        }
    }
}

fn written_scheme(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once(':')?;
    let mut chars = scheme.chars();
    let starts = chars.next().is_some_and(|ch| ch.is_ascii_alphabetic());
    let rest = chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'));
    (starts && rest).then(|| scheme.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::opens_files;

    #[test]
    fn file_urls_are_found_however_chromium_would_still_read_them() {
        let files = [
            "file:///etc/passwd",
            "FiLe:///etc/passwd",
            "fi\tle:///etc/passwd",
            "fi\nle:///etc/passwd",
            "fi\rle:///etc/passwd",
            " \n\u{0}\u{1f}file:///etc/passwd \u{7}",
            "file:/etc/passwd",
            "file://host:99999/etc/passwd",
            "view-source:file:///etc/passwd",
            "VIEW-SOURCE:fi\nle:///etc/passwd",
            "view-sou\trce: \u{1}file:///etc/passwd",
            "view-source:view-source:FILE:///etc/passwd",
        ];
        let unmatched: Vec<_> = files.iter().filter(|url| !opens_files(url)).collect();
        assert!(unmatched.is_empty(), "{unmatched:?}");
        let pages = [
            "https://example.com/file:///etc/passwd",
            "view-source:https://example.com",
            "example.com/file:",
            "filex:///etc/passwd",
            "data:text/html,file:///",
            "",
        ];
        let matched: Vec<_> = pages.iter().filter(|url| opens_files(url)).collect();
        assert!(matched.is_empty(), "{matched:?}");
    }
}
