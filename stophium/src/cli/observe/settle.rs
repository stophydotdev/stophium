//! Waiting for what an action started to come to rest before the page is read.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use crate::cdp::frame::Frame;
use crate::cli::snapshot::{self, FullTree};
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

/// A read of the page: its signature, and the tree it hashed with the document that tree came
/// from, for the snapshot after to use again.
pub(crate) struct Sample {
    pub(crate) signature: (String, u64),
    pub(crate) tree: FullTree,
}

/// Waits until what an action started has come to rest: a document it started to load has
/// loaded, and a page that changed since `start`, its signature before the action, has held
/// still for [`QUIET`], or at once after a `field` action that changed it, which changes the
/// page as it runs; one that has not changed by [`NOTICE`] is read as it is. Gives up quietly
/// after [`LIMIT`]. Gives the last read, when it is still the page as it is.
pub(crate) fn settle(
    frame: &mut Frame,
    start: Option<&(String, u64)>,
    field: bool,
) -> Option<Sample> {
    let started = Instant::now();
    let mut last = sample(frame).ok();
    let mut changed = last.as_ref().map(|last| &last.signature) != start;
    if field && changed {
        return last;
    }
    let mut moved = started;
    let mut fresh = true;
    poll::until(LIMIT, POLL, || {
        let place = (frame.place.session.as_str(), frame.place.id.as_str());
        match page::follow(&mut frame.connection, place, Duration::ZERO, LOAD) {
            Ok(false) => {}
            Ok(true) => (changed, moved, fresh) = (true, Instant::now(), false),
            Err(_) => return Some(()),
        }
        let now = sample(frame).ok();
        let was = last.as_ref().map(|last| &last.signature);
        if now.as_ref().is_none_or(|read| Some(&read.signature) != was) {
            (changed, moved) = (true, Instant::now());
        }
        (last, fresh) = (now, true);
        let quiet = changed && moved.elapsed() >= QUIET;
        (quiet || (!changed && started.elapsed() >= NOTICE)).then_some(())
    });
    last.filter(|_| fresh)
}

/// The page's document and a hash of what it says and what its fields are set to, without the
/// focus an action moves.
pub(crate) fn signature(frame: &mut Frame) -> Result<(String, u64)> {
    sample(frame).map(|sample| sample.signature)
}

fn sample(frame: &mut Frame) -> Result<Sample> {
    let tree = snapshot::full_tree(frame)?;
    let mut hasher = DefaultHasher::new();
    for node in &tree.nodes {
        node.role().hash(&mut hasher);
        node.raw_text().hash(&mut hasher);
        node.set_to().hash(&mut hasher);
    }
    let signature = (frame.loader()?, hasher.finish());
    Ok(Sample { signature, tree })
}
