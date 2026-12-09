//! What one command leaves for the next, kept in the session's record.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::input::{Button, Point};
use crate::overrides::Overrides;

/// State page commands carry from one call to the next.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Carried {
    /// Where the mouse is, so the next move starts from there instead of jumping.
    #[serde(default)]
    pub(crate) mouse: Option<Pointer>,
    /// The frame `stophium frame` chose in each tab, by tab id; a tab without one uses its
    /// main frame.
    #[serde(default)]
    pub(crate) frames: BTreeMap<String, String>,
    /// How to answer the next `confirm` or `prompt`, set by `stophium dialog`.
    #[serde(default)]
    pub(crate) dialog: Option<Answer>,
    /// What `set`, `network route` and `highlight` override in every tab while commands run.
    /// Only the session's own record keeps them, for every context.
    #[serde(default, skip_serializing_if = "Overrides::is_empty")]
    pub(crate) overrides: Overrides,
}

/// The mouse and keyboard on one tab: where the mouse is, in the tab's viewport, the button
/// it holds down, and the keys held down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pointer {
    pub(crate) tab: String,
    pub(crate) at: Point,
    pub(crate) held: Option<Button>,
    #[serde(default)]
    pub(crate) keys: Vec<String>,
}

/// An answer to a dialog: accept, with text for a `prompt`, or dismiss.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub(crate) accept: bool,
    pub(crate) text: Option<String>,
}
