//! Refs: handles on snapshot elements that a later command can still act on.

use std::fmt;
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
        let mut hash = loader.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        let mut letter = |()| {
            let digit = u8::try_from(hash % 26).unwrap_or_default();
            hash /= 26;
            b'a' + digit
        };
        if main {
            Self::Main([(); 3].map(&mut letter))
        } else {
            Self::Frame([(); 5].map(letter))
        }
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
        let letters = String::from_utf8_lossy(self.document.letters());
        write!(f, "@e{}{letters}", self.node)
    }
}

impl FromStr for Ref {
    type Err = Failure;

    /// Reads `@e42kqv`, or `e42kqv` without the `@`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let body = text.strip_prefix('@').unwrap_or(text).strip_prefix('e');
        let digits =
            body.map(|body| body.trim_end_matches(|letter: char| letter.is_ascii_lowercase()));
        let parsed = body.zip(digits).and_then(|(body, digits)| {
            let tail = body.strip_prefix(digits)?.as_bytes();
            let document = match tail.len() {
                3 => Tag::Main(tail.try_into().ok()?),
                _ => Tag::Frame(tail.try_into().ok()?),
            };
            let digits_only = digits.bytes().all(|digit| digit.is_ascii_digit());
            let node = digits.parse().ok().filter(|_| digits_only)?;
            Some(Self { node, document })
        });
        parsed.ok_or_else(|| {
            Failure::new(
                Code::Usage,
                format!("{text:?} is not a ref: expected @e, digits and three or five letters, like @e42kqv"),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Ref, Tag};
    use crate::failure::Code;

    #[test]
    fn refs_print_and_parse_back_and_each_document_gets_its_own_letters() {
        for (main, length) in [(true, 7), (false, 9)] {
            let reference = Ref {
                node: 42,
                document: Tag::of("CD6D6BE32C7EA53519844C74792F09F8", main),
            };
            let printed = reference.to_string();
            assert!(
                printed.starts_with("@e42") && printed.len() == length,
                "{printed}"
            );
            assert_eq!(printed.parse::<Ref>().unwrap(), reference);
            assert_eq!(
                printed.trim_start_matches('@').parse::<Ref>().unwrap(),
                reference
            );
            assert_eq!(Tag::of("A1", main), Tag::of("A1", main));
            assert_ne!(Tag::of("A1", main), Tag::of("A2", main));
        }
        let bad = [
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
        ];
        assert!(bad.iter().all(|bad| {
            bad.parse::<Ref>()
                .is_err_and(|failure| failure.code == Code::Usage)
        }));
    }
}
