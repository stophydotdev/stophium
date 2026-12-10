//! Where input lands: a point in a frame's viewport.

use serde::{Deserialize, Serialize};

/// A point in the frame's viewport, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub(crate) x: f64,
    pub(crate) y: f64,
}
