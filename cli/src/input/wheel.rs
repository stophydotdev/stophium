//! Turning the mouse wheel: whole notches, as a mouse does, or fewer pixels, as a trackpad does.

use serde_json::json;

use super::Hand;
use crate::failure::Result;
use crate::frame::Frame;

/// Pixels one notch of a mouse wheel scrolls in Chrome on Windows.
pub(crate) const NOTCH: f64 = 100.0;
/// The most notches one turn of the wheel takes.
const MAX_NOTCHES: f64 = 50.0;

impl Hand {
    /// Turns the wheel where the mouse is by the whole number of notches nearest each delta:
    /// at least one for a delta that is not zero, and at most [`MAX_NOTCHES`]. Each notch waits
    /// for the one before to land: Chromium merges wheel events that queue up, and the page
    /// would see one event of several notches.
    pub(crate) fn wheel(&mut self, frame: &mut Frame, delta_x: f64, delta_y: f64) -> Result<()> {
        let (across, down) = (notches(delta_x), notches(delta_y));
        self.scale(frame)?;
        let mut turned = 0.0;
        while turned < across.abs().max(down.abs()) {
            let (x, y) = (self.mouse.x, self.mouse.y);
            let (step_x, step_y) = (notch(across, turned), notch(down, turned));
            let wheel = json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": step_x,
                "deltaY": step_y, "modifiers": self.modifiers()});
            frame.top_call("Input.dispatchMouseEvent", wheel)?;
            turned += 1.0;
        }
        Ok(())
    }

    /// Scrolls where the mouse is by `delta_y` pixels in one wheel event, as a trackpad or a
    /// high-resolution wheel sends a delta smaller than a notch. stophium's Chromium gives the
    /// page the `wheelDeltaY` real Chrome pairs with that delta; stock Chromium says a notch.
    pub(crate) fn wheel_by(&mut self, frame: &mut Frame, delta_y: f64) -> Result<()> {
        self.scale(frame)?;
        let (x, y) = (self.mouse.x, self.mouse.y);
        let wheel = json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": delta_y,
            "modifiers": self.modifiers()});
        frame.top_call("Input.dispatchMouseEvent", wheel).map(drop)
    }
}

/// How many notches of the wheel come closest to `delta` pixels, signed.
pub(super) fn notches(delta: f64) -> f64 {
    if delta == 0.0 {
        return 0.0;
    }
    (delta.abs() / NOTCH)
        .round()
        .clamp(1.0, MAX_NOTCHES)
        .copysign(delta)
}

/// The pixels the notch after `turned` others scrolls, on the way to `notches` notches.
fn notch(notches: f64, turned: f64) -> f64 {
    if turned < notches.abs() {
        NOTCH.copysign(notches)
    } else {
        0.0
    }
}
