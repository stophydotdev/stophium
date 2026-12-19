//! Making `read`'s Markdown cheaper to read: links as their text alone, and only the blocks that
//! mention a term.

/// A block longer than this keeps only its lines that mention the term, and its first line.
const BLOCK_CHARS: usize = 800;

/// `markdown` with each link written as its text alone: `[text](address)` becomes `text`.
pub(super) fn unlinked(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(open) = rest.find('[') {
        let (before, after) = rest.split_at(open);
        out.push_str(before);
        let (text, used) = link(after).unwrap_or(("[", 1));
        if used == 1 {
            out.push_str(text);
        } else {
            out.push_str(&unlinked(text));
        }
        rest = after.get(used..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// The text of the link `text` starts with, `[text](address)`, and how many bytes it takes.
fn link(text: &str) -> Option<(&str, usize)> {
    let close = closing(text, '[', ']')?;
    let address = text.get(close + 1..)?;
    if !address.starts_with('(') {
        return None;
    }
    let end = closing(address, '(', ')')?;
    Some((text.get(1..close)?, close + 1 + end + 1))
}

/// Where the bracket that closes the one `text` starts with is, counting nested ones. An
/// address ends at its line.
fn closing(text: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0_usize;
    for (at, letter) in text.char_indices() {
        let gone = letter == '\n' && open == '(';
        depth = match letter {
            _ if gone => return None,
            _ if letter == open => depth + 1,
            _ if letter == close => depth.checked_sub(1)?,
            _ => depth,
        };
        if depth == 0 {
            return Some(at);
        }
    }
    None
}

/// The blocks of `markdown` that mention `term`, case ignored, a blank line apart; a long one,
/// such as a table, keeps only its first line and the lines that mention it.
pub(super) fn matching(markdown: &str, term: &str) -> String {
    let term = term.to_lowercase();
    let mentions = |text: &str| text.to_lowercase().contains(&term);
    let blocks = markdown.split("\n\n").filter(|block| mentions(block));
    let kept = blocks.map(|block| {
        if block.chars().count() <= BLOCK_CHARS {
            return block.to_owned();
        }
        let mut lines = block.lines();
        let first = lines.next().unwrap_or_default();
        let hits = lines.filter(|line| mentions(line));
        [first]
            .into_iter()
            .chain(hits)
            .collect::<Vec<_>>()
            .join("\n")
    });
    kept.collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::{matching, unlinked};

    #[test]
    fn links_keep_their_text_and_nested_brackets_survive() {
        let markdown = "See [the docs](https://a.test/x_(y)) and [[1]](#n1), not [this].";
        assert_eq!(unlinked(markdown), "See the docs and [1], not [this].");
        assert_eq!(unlinked("# [Title](/)\n[a](b"), "# Title\n[a](b");
    }

    #[test]
    fn only_blocks_that_mention_the_term_are_kept_and_long_ones_shrink_to_their_lines() {
        let rows: Vec<String> = (0..60)
            .map(|row| format!("| row {row} | value |"))
            .collect();
        let table = format!("| name | value |\n{}", rows.join("\n"));
        let markdown = format!("# Moon\n\nLanding on July 20.\n\nOther text.\n\n{table}");
        assert_eq!(matching(&markdown, "LANDING"), "Landing on July 20.");
        assert_eq!(
            matching(&markdown, "row 42"),
            "| name | value |\n| row 42 | value |"
        );
        assert_eq!(matching(&markdown, "absent"), "");
    }
}
