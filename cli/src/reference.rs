//! Refs: handles on snapshot elements that a later command can still act on.

use std::fmt::{self, Write as _};
use std::str::FromStr;

use crate::failure::{Code, Failure};

/// A handle on one element of a snapshot, written `@e42kqv`: Chromium's backend node id `42`,
/// then a [`Tag`] for the document the snapshot read.
///
/// A ref holds no state, so a later command can act on a ref an earlier one printed. Node ids
/// restart in every renderer process, and a navigation to another site or a `data:` URL starts
/// a new one, so the same number can name a different element on the next page. The tag
/// catches that: a ref from an earlier document fails with `stale_ref` instead of reaching the
/// wrong element. The tag also names the frame, so a ref inside an iframe acts there directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Ref {
    pub(crate) node: u64,
    pub(crate) document: Tag,
}

/// Lowercase letters hashed from a document's `loaderId`. They change on every new document
/// and stay the same across same-document changes such as `pushState`.
///
/// A ref in the tab's main frame carries three letters and is checked against that one
/// document: a stale one slips through 1 in 17,576 navigations, and then reaches an element
/// only when the navigation started a process that reuses its node id. A ref in an iframe
/// carries five, 1 in 11,881,376, as it is checked against every iframe in the tab and the
/// iframes must not share letters with each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Tag {
    Main([u8; 3]),
    Frame([u8; 5]),
}

impl Tag {
    /// The tag of the document Chromium calls `loader`, in the tab's main frame or an iframe.
    pub(crate) fn of(loader: &str, main: bool) -> Self {
        let hash = loader.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        if main {
            let [first, second, third, _] = hash.to_le_bytes();
            return Self::Main([first, second, third].map(|byte| b'a' + byte % 26));
        }
        let mut rest = hash;
        Self::Frame([(); 5].map(|()| {
            let digit = u8::try_from(rest % 26).unwrap_or_default();
            rest /= 26;
            b'a' + digit
        }))
    }

    fn letters(&self) -> &[u8] {
        match self {
            Self::Main(letters) => letters,
            Self::Frame(letters) => letters,
        }
    }
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "@e{}", self.node)?;
        self.document
            .letters()
            .iter()
            .try_for_each(|letter| f.write_char(char::from(*letter)))
    }
}

impl FromStr for Ref {
    type Err = Failure;

    /// Reads `@e42kqv`, or `e42kqv` without the `@`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || {
            Failure::new(
                Code::Usage,
                format!(
                    "{text:?} is not a ref: expected @e, digits and three or five letters, like @e42kqv"
                ),
            )
        };
        let body = text
            .strip_prefix('@')
            .unwrap_or(text)
            .strip_prefix('e')
            .ok_or_else(invalid)?;
        let digits = body.trim_end_matches(|letter: char| letter.is_ascii_lowercase());
        let tail = body.strip_prefix(digits).unwrap_or_default().as_bytes();
        if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
            return Err(invalid());
        }
        let document = match tail.len() {
            3 => tail.try_into().map(Tag::Main),
            _ => tail.try_into().map(Tag::Frame),
        }
        .map_err(|_| invalid())?;
        Ok(Self {
            node: digits.parse().map_err(|_| invalid())?,
            document,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Ref, Tag};
    use crate::failure::Code;

    #[test]
    fn refs_print_and_parse_back() {
        let loader = "CD6D6BE32C7EA53519844C74792F09F8";
        for (main, length) in [(true, 7), (false, 9)] {
            let reference = Ref {
                node: 42,
                document: Tag::of(loader, main),
            };
            let printed = reference.to_string();
            assert!(printed.starts_with("@e42"), "{printed}");
            assert_eq!(printed.len(), length, "{printed}");
            assert_eq!(printed.parse::<Ref>().unwrap(), reference);
            assert_eq!(
                printed.trim_start_matches('@').parse::<Ref>().unwrap(),
                reference
            );
        }
        for bad in [
            "",
            "@e",
            "@e42",
            "@e42ab",
            "@e42abcd",
            "@e42abcdef",
            "@x42abc",
            "@eabc",
            "@e+4abc",
            "@e4Abc",
        ] {
            assert_eq!(bad.parse::<Ref>().unwrap_err().code, Code::Usage, "{bad}");
        }
    }

    #[test]
    fn each_document_gets_its_own_letters() {
        assert_eq!(Tag::of("A1", true), Tag::of("A1", true));
        assert_ne!(Tag::of("A1", true), Tag::of("A2", true));
        assert_ne!(Tag::of("A1", false), Tag::of("A2", false));
        assert!(
            Tag::of("A1", false)
                .letters()
                .iter()
                .all(u8::is_ascii_lowercase)
        );
    }
}
