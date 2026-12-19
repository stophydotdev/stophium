//! What one command leaves for the next, kept in the session's record.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::cdp::input::{Button, Point};
use crate::cli::overrides::Overrides;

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
    /// The answers `stophium dialog` planned for the next confirms and prompts, in order. Each
    /// confirm or prompt takes the next one, and the last keeps answering the rest of the
    /// dialogs of the command that takes it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) dialogs: Vec<Answer>,
    /// What `set`, `network route` and `highlight` override in every tab while commands run.
    /// Only the session's own record keeps them, for every context.
    #[serde(default, skip_serializing_if = "Overrides::is_empty")]
    pub(crate) overrides: Overrides,
    /// The isolated worlds commands made, which later commands use again while their frame
    /// shows the same document.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) worlds: Vec<World>,
}

/// An isolated world in one document: the target whose session reaches its frame, the frame,
/// the document's loader id and the world's execution context id. Context ids count up in
/// each renderer process, so once the frame moves to another process the same id can name
/// another world, even the page's own; a document never moves, so its loader id rules that out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct World {
    pub(crate) target: String,
    pub(crate) frame: String,
    pub(crate) loader: String,
    pub(crate) id: i64,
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
