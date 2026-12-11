//! The tab's top document, watched alongside the frame inside it that an action is on, as a
//! button in a frame can change the page around the frame.

use super::WATCH;
use super::seen::Seen;
use super::settling::seen;
use crate::failure::Result;
use crate::frame::Frame;

/// Reads what the watch saw and stops it.
const READ: &str = "(() => { const watch = globalThis.stophiumWatch; watch?.stop(); \
    return watch?.seen() ?? null; })()";

/// Starts watching the top document when the frame is another one; says whether it did.
pub(super) fn watch(frame: &mut Frame) -> Result<bool> {
    if frame.in_main() {
        return Ok(false);
    }
    in_top(frame, |frame| {
        frame.evaluate(&format!("({WATCH}).call(document)"))
    })?;
    Ok(true)
}

/// What the watch on the top document saw, once it stopped watching: nothing, when the
/// document it watched is gone.
pub(super) fn seen_there(frame: &mut Frame) -> Result<Seen> {
    let read = in_top(frame, |frame| frame.evaluate(READ))?;
    Ok(if read.is_null() {
        Seen::Unchanged
    } else {
        seen(&read)
    })
}

/// Runs `step` in the top document, then goes back to the frame.
fn in_top<T>(frame: &mut Frame, step: impl FnOnce(&mut Frame) -> Result<T>) -> Result<T> {
    let place = frame.place.clone();
    frame.go(frame.top().clone());
    let done = step(frame);
    frame.go(place);
    done
}
