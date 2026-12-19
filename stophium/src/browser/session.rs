//! A session that parks while idle: its cookies, localStorage and page address are all it
//! keeps, so an idle session holds no context and almost no memory. The next command opens a
//! fresh context with that state and loads the page again.

#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use crate::browser::{Browser, BrowserContext, Context, Loaded};
use crate::failure::Result;
use crate::net::proxy::Bytes;
use crate::state::State;

/// A context that closes once idle for its park window and comes back on its next command.
pub struct Session<'browser> {
    browser: &'browser Browser,
    context: Context,
    park_after: Duration,
    live: Option<BrowserContext<'browser>>,
    saved: State,
    /// The page the last read ended on, loaded again when the session wakes.
    url: Option<String>,
    used: Instant,
}

impl Browser {
    /// A session made with `context` that parks once idle for `park_after`. It opens no
    /// context until its first command.
    #[must_use]
    pub fn session(&self, context: Context, park_after: Duration) -> Session<'_> {
        Session {
            browser: self,
            context,
            park_after,
            live: None,
            saved: State::default(),
            url: None,
            used: Instant::now(),
        }
    }
}

impl<'browser> Session<'browser> {
    /// Reads `url` within `deadline`, in the live context, or in a fresh one with the parked
    /// state.
    ///
    /// # Errors
    /// Returns an error if the context cannot open, its state cannot load, or the read fails.
    pub fn read(&mut self, url: &str, deadline: Duration) -> Result<Loaded> {
        let loaded = self.context()?.read(url, deadline)?;
        self.url = Some(loaded.url.clone());
        self.used = Instant::now();
        Ok(loaded)
    }

    /// The live context, waking the session if it is parked: a fresh context gets the parked
    /// cookies and localStorage, and loads the page it showed again within `deadline`.
    ///
    /// # Errors
    /// Returns an error if the context cannot open, its state cannot load, or the page fails.
    pub fn wake(&mut self, deadline: Duration) -> Result<&BrowserContext<'browser>> {
        if self.live.is_none()
            && let Some(url) = self.url.clone()
        {
            self.read(&url, deadline)?;
        }
        self.used = Instant::now();
        self.context()
    }

    /// Parks the session if no command came for its park window. Returns whether it is
    /// parked.
    ///
    /// # Errors
    /// Returns an error if the context's state cannot be read; the session stays live.
    pub fn park_if_idle(&mut self) -> Result<bool> {
        if self.used.elapsed() >= self.park_after {
            self.park()?;
        }
        Ok(self.parked())
    }

    /// Keeps the context's cookies and localStorage, then closes it.
    ///
    /// # Errors
    /// Returns an error if the context's state cannot be read; the session stays live.
    pub fn park(&mut self) -> Result<()> {
        if let Some(live) = &self.live {
            self.saved = live.state()?;
        }
        if let Some(live) = self.live.take() {
            let _carried: Bytes = live.close();
        }
        Ok(())
    }

    /// Whether the session holds no context now.
    #[must_use]
    pub fn parked(&self) -> bool {
        self.live.is_none()
    }

    /// The cookies and localStorage kept when the session last parked.
    #[must_use]
    pub fn saved(&self) -> &State {
        &self.saved
    }

    fn context(&mut self) -> Result<&BrowserContext<'browser>> {
        let live = if let Some(live) = self.live.take() {
            live
        } else {
            let fresh = self.browser.context(self.context.clone())?;
            fresh.load_state(&self.saved)?;
            fresh
        };
        Ok(self.live.insert(live))
    }
}
