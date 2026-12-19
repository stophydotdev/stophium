//! Refs: handles on snapshot elements that a later command can still act on.

use std::fmt;
use std::str::FromStr;

use crate::failure::{Code, Failure};

/// A handle on one element of a snapshot, written `@42kqv`: Chromium's backend node id `42`,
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

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.letters()))
    }
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "@{}{}", self.node, self.document)
    }
}

impl FromStr for Ref {
    type Err = Failure;

    /// Reads `@42kqv`, or `42kqv` without the `@`, each also with an `e` before the digits as
    /// refs were once written.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let body = text.strip_prefix('@').unwrap_or(text);
        let body = body.strip_prefix('e').unwrap_or(body);
        let digits = body.trim_end_matches(|letter: char| letter.is_ascii_lowercase());
        let tail = body.strip_prefix(digits).unwrap_or_default().as_bytes();
        let document = match tail.len() {
            3 => tail.try_into().ok().map(Tag::Main),
            _ => tail.try_into().ok().map(Tag::Frame),
        };
        let digits_only = digits.bytes().all(|digit| digit.is_ascii_digit());
        let node = digits.parse().ok().filter(|_| digits_only);
        node.zip(document)
            .map(|(id, tag)| Self {
                node: id,
                document: tag,
            })
            .ok_or_else(|| {
                Failure::new(
                    Code::Usage,
                    format!("{text:?} is not a ref: expected @, digits and three or five letters, like @42kqv"),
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
        for (main, length) in [(true, 6), (false, 8)] {
            let reference = Ref {
                node: 42,
                document: Tag::of("CD6D6BE32C7EA53519844C74792F09F8", main),
            };
            let printed = reference.to_string();
            assert!(
                printed.starts_with("@42") && printed.len() == length,
                "{printed}"
            );
            assert_eq!(printed.parse::<Ref>().unwrap(), reference);
            let once = printed.replacen('@', "@e", 1);
            let forms = [&printed, printed.trim_start_matches('@'), &once];
            assert!(
                forms
                    .iter()
                    .all(|form| form.parse().ok() == Some(reference))
            );
            assert_eq!(Tag::of("A1", main), Tag::of("A1", main));
            assert_ne!(Tag::of("A1", main), Tag::of("A2", main));
        }
        let bad = [
            "",
            "@e",
            "@42",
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
