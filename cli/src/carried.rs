//! What one command leaves for the next, kept in the session's record.

use serde::{Deserialize, Serialize};

use crate::input::{Button, Point};

/// State page commands carry from one call to the next.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Carried {
    /// Where the mouse is, so the next move starts from there instead of jumping.
    #[serde(default)]
    pub(crate) mouse: Option<Pointer>,
}

/// The mouse on one tab: where it is, in the tab's viewport, and the button it holds down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pointer {
    pub(crate) tab: String,
    pub(crate) at: Point,
    pub(crate) held: Option<Button>,
}
