//! What changed on a page between two snapshots, so an agent reads only that.
//!
//! An element with a ref is matched by its ref, which stays the same while its document does:
//! it is added, removed, or changed when its line reads differently. A line without a ref, such
//! as text or a heading, is matched by what it says, so it is only added or removed.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::Page;
use super::ax::clip;
pub(crate) use super::region::{Mode, Region};

/// How many characters of the line around a change name it.
const PARENT_CHARS: usize = 80;

/// The last snapshot of a tab, every line of it, kept between commands to diff the next one
/// against.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Kept {
    /// The tag of the document it read: another one means the page is new.
    pub(crate) document: String,
    pub(crate) mode: Mode,
    lines: Vec<Shown>,
}

/// One line as the agent reads it, without its indent or a `focused` state, as focus moves
/// with every action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Shown {
    depth: usize,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    reference: Option<String>,
    text: String,
    #[serde(default)]
    role: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    states: Vec<String>,
}

/// One line that changed: `+` added, `-` removed or `~` changed, with the line it sits in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) mark: char,
    pub(crate) reference: Option<String>,
    pub(crate) text: String,
    pub(crate) parent: String,
    /// Chromium's role, `text` for a block of text, and the states the line shows.
    pub(crate) role: String,
    pub(crate) states: Vec<String>,
}

impl Kept {
    pub(crate) fn of(page: &Page, mode: Mode) -> Self {
        let line = |line: &super::Line| {
            let mut unfocused = line.clone();
            unfocused.states.retain(|state| state != "focused");
            Shown {
                depth: line.depth,
                reference: line.reference.map(|reference| reference.to_string()),
                text: unfocused.to_string().trim_start().to_owned(),
                role: unfocused.role.clone(),
                states: unfocused.states,
            }
        };
        Self {
            document: page.document.to_string(),
            mode,
            lines: page.lines.iter().map(line).collect(),
        }
    }

    /// Every line, each as a [`Change`] marked `=`.
    pub(crate) fn all(&self) -> Vec<Change> {
        let placed = self.placed().into_iter();
        placed
            .map(|(line, parent)| line.change('=', parent))
            .collect()
    }

    /// Each line with the text of the line it sits in, or `page` at the top.
    fn placed(&self) -> Vec<(&Shown, String)> {
        let mut around: Vec<&Shown> = Vec::new();
        let mut placed = Vec::new();
        for line in &self.lines {
            let inside = around.iter().take_while(|open| open.depth < line.depth);
            around.truncate(inside.count());
            let parent = around.last();
            let parent = parent.map_or_else(|| "page".to_owned(), |open| open.text.clone());
            placed.push((line, clip(&parent, PARENT_CHARS)));
            around.push(line);
        }
        placed
    }
}

impl Shown {
    fn change(&self, mark: char, parent: String) -> Change {
        Change {
            mark,
            reference: self.reference.clone(),
            text: self.text.clone(),
            parent,
            role: self.role.clone(),
            states: self.states.clone(),
        }
    }
}

/// What changed from `old` to `new`, read in `new`'s mode: removed lines in `old`'s order,
/// then added and changed ones in `new`'s.
pub(crate) fn diff(old: &Kept, new: &Kept) -> Vec<Change> {
    let by_ref = |kept: &Kept| -> HashMap<String, String> {
        let refs = kept.lines.iter();
        let refs = refs.filter_map(|line| Some((line.reference.clone()?, line.text.clone())));
        refs.collect()
    };
    let (old_refs, new_refs) = (by_ref(old), by_ref(new));
    let mut unmatched: HashMap<&str, usize> = HashMap::new();
    for line in old.lines.iter().filter(|line| line.reference.is_none()) {
        *unmatched.entry(&line.text).or_default() += 1;
    }
    let mut later = Vec::new();
    for (line, parent) in new.placed() {
        let mark = match &line.reference {
            Some(reference) => match old_refs.get(reference) {
                None => Some('+'),
                Some(was) if *was != line.text => Some('~'),
                Some(_) => None,
            },
            None => match unmatched.get_mut(line.text.as_str()) {
                Some(count) if *count > 0 => {
                    *count -= 1;
                    None
                }
                _ => Some('+'),
            },
        };
        later.extend(mark.map(|mark| line.change(mark, parent)));
    }
    let mut changes = Vec::new();
    for (line, parent) in old.placed() {
        let gone = match &line.reference {
            Some(reference) => !new_refs.contains_key(reference),
            None => unmatched.get_mut(line.text.as_str()).is_some_and(|count| {
                let left = *count > 0;
                *count = count.saturating_sub(1);
                left
            }),
        };
        if gone {
            changes.push(line.change('-', parent));
        }
    }
    changes.extend(later);
    let interactive = new.mode.has(Region::Interactive);
    let read = |change: &Change| !interactive || change.reference.is_some();
    changes.retain(read);
    changes
}

/// The changes as text: a count, then each change under the line it sits in, which is named
/// once for a run of changes in it.
pub(crate) fn text(changes: &[Change]) -> String {
    let counts = [('+', "added"), ('-', "removed"), ('~', "changed")].map(|(mark, what)| {
        let count = changes.iter().filter(|change| change.mark == mark).count();
        (count > 0).then(|| format!("{count} {what}"))
    });
    let counts: Vec<String> = counts.into_iter().flatten().collect();
    let mut lines = vec![format!("page changed: {}", counts.join(", "))];
    let mut parent = None;
    for change in changes {
        if parent != Some(&change.parent) {
            lines.push(format!("in {}", change.parent));
            parent = Some(&change.parent);
        }
        lines.push(format!("  {} {}", change.mark, change.text));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{Kept, Mode, Shown, diff, text};

    fn kept(interactive: bool, lines: &[(usize, Option<&str>, &str)]) -> Kept {
        let line = |&(depth, reference, text): &(usize, Option<&str>, &str)| Shown {
            depth,
            reference: reference.map(str::to_owned),
            text: text.to_owned(),
            role: String::new(),
            states: Vec::new(),
        };
        Kept {
            document: "kqv".to_owned(),
            mode: Mode::whole(interactive, 20_000),
            lines: lines.iter().map(line).collect(),
        }
    }

    #[test]
    fn refs_match_by_ref_and_text_by_what_it_says_each_change_under_its_parent() {
        let before = kept(
            false,
            &[
                (0, None, "# Sign in"),
                (0, None, "form \"Login\""),
                (1, Some("@3kqv"), "@3kqv textbox Email"),
                (1, Some("@4kqv"), "@4kqv button Continue"),
                (1, None, "Loading"),
                (0, Some("@9kqv"), "@9kqv link Help"),
            ],
        );
        let after = kept(
            false,
            &[
                (0, None, "# Sign in"),
                (0, None, "form \"Login\""),
                (1, Some("@3kqv"), "@3kqv textbox Email = ada@example.com"),
                (1, Some("@4kqv"), "@4kqv button Continue"),
                (1, None, "Wrong password"),
                (1, Some("@7kqv"), "@7kqv link Reset it"),
            ],
        );
        let changes = diff(&before, &after);
        assert_eq!(
            text(&changes),
            "page changed: 2 added, 2 removed, 1 changed\n\
             in form \"Login\"\n  - Loading\n\
             in page\n  - @9kqv link Help\n\
             in form \"Login\"\n  ~ @3kqv textbox Email = ada@example.com\n  \
             + Wrong password\n  + @7kqv link Reset it"
        );
        assert_eq!(diff(&after, &after), []);
        let interactive = kept(true, &[]);
        let only_refs = diff(
            &before,
            &Kept {
                mode: interactive.mode,
                ..after
            },
        );
        assert!(only_refs.iter().all(|change| change.reference.is_some()));
        assert_eq!(only_refs.len(), 3);
    }

    #[test]
    fn repeated_text_is_matched_once_per_line() {
        let before = kept(false, &[(0, None, "Item"), (0, None, "Item")]);
        let after = kept(
            false,
            &[(0, None, "Item"), (0, None, "Item"), (0, None, "Item")],
        );
        let added = diff(&before, &after);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].mark, '+');
        let removed = diff(&after, &before);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].mark, '-');
    }
}
