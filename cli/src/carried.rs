//! What one command leaves for the next, kept in the session's record.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// State page commands carry from one call to the next.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Carried {
    /// The frame chosen in each tab, by tab id; a tab without one uses its main frame.
    #[serde(default)]
    pub(crate) frames: BTreeMap<String, String>,
    /// How to answer the next `confirm` or `prompt`, when one was planned.
    #[serde(default)]
    pub(crate) dialog: Option<Answer>,
}

/// An answer to a dialog: accept, with text for a `prompt`, or dismiss.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub(crate) accept: bool,
    pub(crate) text: Option<String>,
}
