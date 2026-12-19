//! Waiting for what an action started to come to rest before the page is read.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use crate::cdp::frame::Frame;
use crate::cli::snapshot;
use crate::failure::Result;
use crate::{browser::page, poll};

const POLL: Duration = Duration::from_millis(100);
/// The page is settled once it holds still this long after an action.
const QUIET: Duration = Duration::from_millis(300);
/// Past this, a page that keeps changing, such as one with a ticking clock, is read as it is.
const LIMIT: Duration = Duration::from_secs(5);
/// How long a page an action started to load may take to load, as long as `open` allows.
const LOAD: Duration = Duration::from_secs(30);

/// Waits until the page holds still for [`QUIET`]: a document an action started to load has
/// loaded and what the page says has stopped changing. Gives up quietly after [`LIMIT`].
pub(crate) fn settle(frame: &mut Frame) {
    let mut last = signature(frame).ok();
    let mut moved = Instant::now();
    poll::until(LIMIT, POLL, || {
        let place = (frame.place.session.as_str(), frame.place.id.as_str());
        match page::follow(&mut frame.connection, place, Duration::ZERO, LOAD) {
            Ok(false) => {}
            Ok(true) => moved = Instant::now(),
            Err(_) => return Some(()),
        }
        let now = signature(frame).ok();
        if now != last {
            (last, moved) = (now, Instant::now());
        }
        (moved.elapsed() >= QUIET).then_some(())
    });
}

/// The page's document and a hash of what it says, without the focus an action moves.
pub(crate) fn signature(frame: &mut Frame) -> Result<(String, u64)> {
    let mut hasher = DefaultHasher::new();
    for node in snapshot::full_tree(frame)?.nodes {
        node.role().hash(&mut hasher);
        node.raw_text().hash(&mut hasher);
    }
    Ok((frame.loader()?, hasher.finish()))
}
