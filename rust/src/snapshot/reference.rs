//! Refs: handles on snapshot elements that a later process can still act on.

use std::fmt::{self, Write as _};
use std::str::FromStr;

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::page::Page;

/// A handle on one element of a [`Snapshot`](super::Snapshot), written `@e42kqv`: Chromium's
/// backend node id `42`, then three letters for the document the snapshot read.
///
/// A ref holds no state, so a later process can act on a ref an earlier one printed. Node
/// ids restart in every renderer process, and a navigation to another site or a `data:` URL
/// starts a new one, so the same number can name a different element on the next page. The
/// letters catch that: a ref from an earlier document fails instead of reaching the wrong
/// element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ref {
    node: u64,
    document: [u8; 3],
}

/// Where an element is, in CSS pixels from the top left of the viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width of the border box.
    pub width: f64,
    /// Height of the border box.
    pub height: f64,
}

/// Text that is not a [`Ref`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseRefError(String);

impl Ref {
    pub(super) fn new(node: u64, document: [u8; 3]) -> Self {
        Self { node, document }
    }

    /// Chromium's `backendNodeId` of the element, for DevTools calls such as `DOM.focus`.
    #[must_use]
    pub fn backend_node_id(self) -> u64 {
        self.node
    }
}

impl Rect {
    /// The middle of the box, where a click lands.
    #[must_use]
    pub fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

impl Page<'_> {
    /// Scrolls the element into view if it is not, then returns its border box.
    ///
    /// # Errors
    ///
    /// [`Error::Page`] that says to take a new snapshot when the ref is from an earlier
    /// document or its element was removed, and that it is hidden when it has no box.
    pub fn ref_box(&self, target: Ref) -> Result<Rect> {
        if document(&self.loader()?) != target.document {
            return Err(Error::Page(format!(
                "{target} is from an earlier page: take a new snapshot"
            )));
        }
        let node = json!({"backendNodeId": target.node});
        self.call("DOM.scrollIntoViewIfNeeded", node.clone())
            .map_err(|error| lost(target, error))?;
        let model = self
            .call("DOM.getBoxModel", node)
            .map_err(|error| lost(target, error))?;
        let quad: Vec<f64> = model
            .pointer("/model/border")
            .and_then(Value::as_array)
            .map_or_default(|quad| quad.iter().filter_map(Value::as_f64).collect());
        bounds(&quad)
            .ok_or_else(|| Error::Page(format!("DOM.getBoxModel returned no box for {target}")))
    }
}

/// Three letters from a hash of the document's loader id.
pub(super) fn document(loader: &str) -> [u8; 3] {
    let hash = loader.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    let [first, second, third, _] = hash.to_le_bytes();
    [first, second, third].map(|byte| b'a' + byte % 26)
}

fn lost(target: Ref, error: Error) -> Error {
    let Error::Protocol { message, .. } = &error else {
        return error;
    };
    if message.contains("detached") || message.contains("No node") {
        Error::Page(format!(
            "{target} is no longer on the page: take a new snapshot"
        ))
    } else if message.contains("layout object") || message.contains("box model") {
        Error::Page(format!("{target} is hidden: it has no box on the page"))
    } else {
        error
    }
}

fn bounds(quad: &[f64]) -> Option<Rect> {
    if quad.len() != 8 {
        return None;
    }
    let (x, width) = span(quad.iter().step_by(2));
    let (y, height) = span(quad.iter().skip(1).step_by(2));
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn span<'q>(values: impl Iterator<Item = &'q f64> + Clone) -> (f64, f64) {
    let low = values.clone().copied().fold(f64::INFINITY, f64::min);
    let high = values.copied().fold(f64::NEG_INFINITY, f64::max);
    (low, high - low)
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
    type Err = ParseRefError;

    /// Reads `@e42kqv`, or `e42kqv` without the `@`.
    fn from_str(text: &str) -> std::result::Result<Self, Self::Err> {
        let invalid = || ParseRefError(text.to_owned());
        let body = text
            .strip_prefix('@')
            .unwrap_or(text)
            .strip_prefix('e')
            .ok_or_else(invalid)?;
        let digits = body.trim_end_matches(|letter: char| letter.is_ascii_lowercase());
        let letters = body.strip_prefix(digits).unwrap_or_default();
        if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
            return Err(invalid());
        }
        Ok(Self {
            node: digits.parse().map_err(|_| invalid())?,
            document: letters.as_bytes().try_into().map_err(|_| invalid())?,
        })
    }
}

impl fmt::Display for ParseRefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} is not a ref: expected @e, digits and three letters, like @e42kqv",
            self.0
        )
    }
}

impl std::error::Error for ParseRefError {}

#[cfg(test)]
mod tests {
    use super::{Rect, Ref, bounds, document};

    #[test]
    fn refs_print_and_parse_back() {
        let reference = Ref::new(42, document("CD6D6BE32C7EA53519844C74792F09F8"));
        let printed = reference.to_string();
        assert!(printed.starts_with("@e42"), "{printed}");
        assert_eq!(printed.len(), 7, "{printed}");
        assert_eq!(printed.parse::<Ref>(), Ok(reference));
        assert_eq!(
            printed.trim_start_matches('@').parse::<Ref>(),
            Ok(reference)
        );
        assert_eq!(reference.backend_node_id(), 42);
        for bad in [
            "", "@e", "@e42", "@e42ab", "@e42abcd", "@x42abc", "@eabc", "@e+4abc", "@e4Abc",
        ] {
            let error = bad.parse::<Ref>().unwrap_err();
            assert!(error.to_string().contains("is not a ref"), "{bad}: {error}");
        }
    }

    #[test]
    fn each_document_gets_its_own_letters() {
        assert_eq!(document("A1"), document("A1"));
        assert_ne!(document("A1"), document("A2"));
        assert!(document("A1").iter().all(u8::is_ascii_lowercase));
    }

    #[test]
    fn a_box_spans_its_quad() {
        let rect = bounds(&[10.0, 20.0, 50.0, 20.0, 50.0, 30.0, 10.0, 30.0]).unwrap();
        assert_eq!(
            rect,
            Rect {
                x: 10.0,
                y: 20.0,
                width: 40.0,
                height: 10.0
            }
        );
        assert_eq!(rect.center(), (30.0, 25.0));
        assert_eq!(bounds(&[1.0, 2.0]), None);
    }
}
