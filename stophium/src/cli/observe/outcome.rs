//! What an action did, in a line or two, so the agent needs no snapshot to check it: a page it
//! navigated to, a dialog that opened or closed, an alert or error message that showed, a field
//! that became invalid.

use crate::cli::snapshot::diff::Change;

/// Words that make new text read as an error message.
const ERROR_WORDS: [&str; 11] = [
    "error",
    "invalid",
    "incorrect",
    "failed",
    "wrong",
    "required",
    "not found",
    "try again",
    "denied",
    "unable",
    "expired",
];

/// At most this many lines, the first ones found.
const MOST: usize = 4;

/// The lines that say what an action did, from what changed on the page, or from every line
/// of a new page as [`crate::cli::snapshot::diff::Kept::all`] gives them: only an alert, a
/// dialog and an invalid field say anything there, as text a page always shows is no news.
pub(super) fn said(navigated: Option<&str>, changes: &[Change]) -> Vec<String> {
    let mut lines: Vec<String> = navigated
        .map(|url| format!("navigated to {url}"))
        .into_iter()
        .collect();
    for change in changes {
        let Some(line) = notable(change) else {
            continue;
        };
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines.truncate(MOST);
    lines
}

fn notable(change: &Change) -> Option<String> {
    let shown = change.mark != '-';
    let text = &change.text;
    match change.role.as_str() {
        "dialog" | "alertdialog" if shown => Some(format!("opened: {text}")),
        "dialog" | "alertdialog" => Some(format!("closed: {text}")),
        "text" if shown && change.parent.starts_with("alert") => Some(format!("alert: {text}")),
        "text" if change.mark == '+' && error_like(text) => Some(format!("error shown: {text}")),
        _ if shown && change.states.iter().any(|state| state == "invalid") => {
            Some(format!("invalid: {text}"))
        }
        _ => None,
    }
}

fn error_like(text: &str) -> bool {
    let lower = text.to_lowercase();
    ERROR_WORDS.iter().any(|word| lower.contains(word))
}

#[cfg(test)]
mod tests {
    use super::said;
    use crate::cli::snapshot::diff::Change;

    /// A change whose states are the words of its text that are `invalid`.
    fn change((mark, role, text, parent): (char, &str, &str, &str)) -> Change {
        let states = text.split(' ').filter(|word| *word == "invalid");
        Change {
            mark,
            reference: None,
            text: text.to_owned(),
            parent: parent.to_owned(),
            role: role.to_owned(),
            states: states.map(str::to_owned).collect(),
        }
    }

    #[test]
    fn dialogs_alerts_errors_and_invalid_fields_are_said_once_each() {
        let changes = [
            change(('+', "dialog", "dialog \"Cart\"", "page")),
            change(('-', "dialog", "dialog \"Promo\"", "page")),
            change(('+', "text", "Saved", "alert")),
            change(('+', "text", "Wrong password, try again", "form")),
            change(('+', "text", "Wrong password, try again", "form")),
            change(('+', "text", "Welcome back", "main")),
            change(('~', "textbox", "@3kqv invalid textbox Email", "form")),
        ];
        assert_eq!(
            said(Some("https://a.test/"), &changes),
            [
                "navigated to https://a.test/",
                "opened: dialog \"Cart\"",
                "closed: dialog \"Promo\"",
                "alert: Saved",
            ]
        );
        assert_eq!(
            said(None, &changes[3..]),
            [
                "error shown: Wrong password, try again",
                "invalid: @3kqv invalid textbox Email"
            ]
        );
        let page = [change(('=', "text", "Wrong password", "form"))];
        assert_eq!(said(None, &page), Vec::<String>::new());
    }
}
