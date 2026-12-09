//! The watch a long-lived `batch` or `mcp` keeps for all its commands.

use std::cell::RefCell;

use super::Watch;

/// The watch a long-lived `batch` or `mcp` keeps for all its commands, stopped when dropped.
pub(crate) struct Kept<S>(RefCell<Option<Watch<S>>>);

impl<S> Default for Kept<S> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<S> Kept<S> {
    /// Runs `using` on the kept watch once it watches the browser at `ws_url`: one that
    /// stopped, or watches another browser, is stopped and replaced by what `start` starts.
    /// `None` when that could not attach.
    pub(crate) fn on<T>(
        &self,
        ws_url: &str,
        start: impl FnOnce() -> Option<Watch<S>>,
        using: impl FnOnce(&Watch<S>) -> T,
    ) -> Option<T> {
        let mut kept = self.0.borrow_mut();
        let stale = |watch: &mut Watch<S>| watch.ws_url != ws_url || !watch.running();
        if let Some(stale) = kept.take_if(stale) {
            stale.stop();
        }
        if kept.is_none() {
            *kept = start();
        }
        kept.as_ref().map(using)
    }

    /// Runs `using` on the kept watch, if there is one.
    pub(crate) fn with<T>(&self, using: impl FnOnce(&Watch<S>) -> T) -> Option<T> {
        self.0.borrow().as_ref().map(using)
    }

    /// Stops the kept watch, if there is one.
    pub(crate) fn stop(&self) {
        if let Some(watch) = self.0.borrow_mut().take() {
            watch.stop();
        }
    }

    /// Tells the kept watch, if there is one, to stop without waiting, as [`Watch::end`] does.
    pub(crate) fn end(&self) {
        if let Some(watch) = self.0.borrow_mut().take() {
            watch.end();
        }
    }
}

impl<S> Drop for Kept<S> {
    fn drop(&mut self) {
        self.stop();
    }
}
