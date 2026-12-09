//! Refs: handles on snapshot elements that a later command can still act on.

use std::fmt::{self, Write as _};
use std::str::FromStr;

use crate::failure::{Code, Failure};

/// A handle on one element of a snapshot, written `@e42kqv`: Chromium's backend node id `42`,
/// then three letters for the document the snapshot read.
///
/// A ref holds no state, so a later command can act on a ref an earlier one printed. Node ids
/// restart in every renderer process, and a navigation to another site or a `data:` URL starts
/// a new one, so the same number can name a different element on the next page. The letters
/// catch that: a ref from an earlier document fails with `stale_ref` instead of reaching the
/// wrong element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Ref {
    pub(crate) node: u64,
    pub(crate) document: Letters,
}

/// Three lowercase letters hashed from a document's `loaderId`. They change on every new
/// document and stay the same across same-document changes such as `pushState`.
pub(crate) type Letters = [u8; 3];

/// The letters for the document Chromium calls `loader`.
pub(crate) fn letters(loader: &str) -> Letters {
    let hash = loader.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    let [first, second, third, _] = hash.to_le_bytes();
    [first, second, third].map(|byte| b'a' + byte % 26)
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "@e{}", self.node)?;
        self.document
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
                    "{text:?} is not a ref: expected @e, digits and three letters, like @e42kqv"
                ),
            )
        };
        let body = text
            .strip_prefix('@')
            .unwrap_or(text)
            .strip_prefix('e')
            .ok_or_else(invalid)?;
        let digits = body.trim_end_matches(|letter: char| letter.is_ascii_lowercase());
        let tail = body.strip_prefix(digits).unwrap_or_default();
        if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
            return Err(invalid());
        }
        Ok(Self {
            node: digits.parse().map_err(|_| invalid())?,
            document: tail.as_bytes().try_into().map_err(|_| invalid())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Ref, letters};
    use crate::failure::Code;

    #[test]
    fn refs_print_and_parse_back() {
        let reference = Ref {
            node: 42,
            document: letters("CD6D6BE32C7EA53519844C74792F09F8"),
        };
        let printed = reference.to_string();
        assert!(printed.starts_with("@e42"), "{printed}");
        assert_eq!(printed.len(), 7, "{printed}");
        assert_eq!(printed.parse::<Ref>().unwrap(), reference);
        assert_eq!(
            printed.trim_start_matches('@').parse::<Ref>().unwrap(),
            reference
        );
        for bad in [
            "", "@e", "@e42", "@e42ab", "@e42abcd", "@x42abc", "@eabc", "@e+4abc", "@e4Abc",
        ] {
            assert_eq!(bad.parse::<Ref>().unwrap_err().code, Code::Usage, "{bad}");
        }
    }

    #[test]
    fn each_document_gets_its_own_letters() {
        assert_eq!(letters("A1"), letters("A1"));
        assert_ne!(letters("A1"), letters("A2"));
        assert!(letters("A1").iter().all(u8::is_ascii_lowercase));
    }
}
