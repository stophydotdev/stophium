use std::iter;

pub(crate) fn glob(pattern: &str, text: &str, across: bool) -> bool {
    let text: Vec<char> = text.chars().collect();
    let mut ends: Vec<bool> = iter::once(true).chain(text.iter().map(|_| false)).collect();
    let mut pattern = pattern.chars().peekable();
    while let Some(wanted) = pattern.next() {
        ends = if wanted == '*' {
            star(&ends, &text, pattern.next_if_eq(&'*').is_some() || across)
        } else {
            let step = ends.iter().zip(&text);
            let step = step.map(|(here, character)| *here && *character == wanted);
            iter::once(false).chain(step).collect()
        };
    }
    ends.last() == Some(&true)
}

fn star(starts: &[bool], text: &[char], any: bool) -> Vec<bool> {
    let before = iter::once(&'/').chain(text);
    let reach = starts
        .iter()
        .zip(before)
        .scan(false, |on, (start, character)| {
            *on = *start || (*on && (any || *character != '/'));
            Some(*on)
        });
    reach.collect()
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn url_patterns_match_like_playwright_globs_or_across_slashes() {
        assert!(glob(
            "**/dashboard",
            "https://example.com/app/dashboard",
            false
        ));
        assert!(glob(
            "https://example.com/*",
            "https://example.com/login",
            false
        ));
        assert!(!glob(
            "https://example.com/*",
            "https://example.com/a/b",
            false
        ));
        assert!(glob("**/item/*?x=1", "http://h/item/42?x=1", false));
        assert!(glob("http://h/", "http://h/", false) && !glob("http://h/", "http://h/x", false));
        assert!(glob("**", "", false));
        assert!(!glob(
            &format!("{}b", "**a".repeat(20)),
            &format!("/{}", "a".repeat(40)),
            false
        ));
        assert!(glob("*/api/*", "http://127.0.0.1:8000/api/items", true));
        let paged = "https://shop.example/v2/api/items?page=2";
        assert!(glob("**/api/**", paged, true));
        assert!(!glob("*/api/*", "https://shop.example/apis/items", true));
    }
}
