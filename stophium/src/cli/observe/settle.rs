//! Waiting for what an action started to come to rest before the page is read.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use crate::cdp::frame::Frame;
use crate::cli::snapshot;
use crate::failure::Result;
use crate::{browser::page, poll};

const POLL: Duration = Duration::from_millis(50);
/// A page that changed is settled once it holds still this long.
const QUIET: Duration = Duration::from_millis(150);
/// A page that has neither changed nor started to load another by then did not react, or
/// reacts later than an agent should wait for.
const NOTICE: Duration = Duration::from_millis(500);
/// Past this, a page that keeps changing, such as one with a ticking clock, is read as it is.
const LIMIT: Duration = Duration::from_secs(5);
/// How long a page an action started to load may take to load, as long as `open` allows.
const LOAD: Duration = Duration::from_secs(30);

/// Waits until what an action started has come to rest: a document it started to load has
/// loaded, and a page that changed since `start`, its signature before the action, has held
/// still for [`QUIET`]; one that has not changed by [`NOTICE`] is read as it is. Gives up
/// quietly after [`LIMIT`].
pub(crate) fn settle(frame: &mut Frame, start: Option<&(String, u64)>) {
    let started = Instant::now();
    let mut last = signature(frame).ok();
    let mut changed = last.as_ref() != start;
    let mut moved = started;
    poll::until(LIMIT, POLL, || {
        let place = (frame.place.session.as_str(), frame.place.id.as_str());
        match page::follow(&mut frame.connection, place, Duration::ZERO, LOAD) {
            Ok(false) => {}
            Ok(true) => (changed, moved) = (true, Instant::now()),
            Err(_) => return Some(()),
        }
        let now = signature(frame).ok();
        if now != last {
            (last, changed, moved) = (now, true, Instant::now());
        }
        let quiet = changed && moved.elapsed() >= QUIET;
        (quiet || (!changed && started.elapsed() >= NOTICE)).then_some(())
    });
}

/// The page's document and a hash of what it says and what its fields are set to, without the
/// focus an action moves.
pub(crate) fn signature(frame: &mut Frame) -> Result<(String, u64)> {
    let mut hasher = DefaultHasher::new();
    for node in snapshot::full_tree(frame)?.nodes {
        node.role().hash(&mut hasher);
        node.raw_text().hash(&mut hasher);
        node.set_to().hash(&mut hasher);
    }
    Ok((frame.loader()?, hasher.finish()))
}
