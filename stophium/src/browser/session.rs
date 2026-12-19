//! A session that parks while idle: its cookies, localStorage and page address are all it
//! keeps, so an idle session holds no context and almost no memory. The next command opens a
//! fresh context with that state and loads the page again.

mod parked;
#[cfg(test)]
mod tests;

pub use parked::Parked;

use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::browser::limit::{Budget, Limits, deadline_after};
use crate::browser::{Admission, Admitted, Browser, BrowserContext, Context, Loaded};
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
    /// The CPU slots and memory each command waits for, if any.
    admission: Option<&'browser Admission>,
}

impl Browser {
    /// A session made with `context` that parks once idle for `park_after`. It opens no
    /// context until its first command.
    #[must_use]
    pub fn session(&self, context: Context, park_after: Duration) -> Session<'_> {
        self.resume(Parked::new(context), park_after)
    }

    /// A session parked anywhere, as [`Session::into_parked`] gave it, parked here until its
    /// next command wakes it on this browser.
    #[must_use]
    pub fn resume(&self, parked: Parked, park_after: Duration) -> Session<'_> {
        Session {
            browser: self,
            context: parked.context,
            park_after,
            live: None,
            saved: parked.state,
            url: parked.url,
            used: Instant::now(),
            admission: None,
        }
    }
}

impl<'browser> Session<'browser> {
    /// Has each read and wake wait for a slot of `admission` first, within its deadline, as
    /// opening a context and loading a page take the CPU a pool's reads take. It waits for
    /// room in memory too, even when nothing else runs: a woken context stays, and a burst of
    /// wakes must not fill the machine. One that finds no room within a second fails with
    /// `busy`, for its caller to retry on another machine.
    #[must_use]
    pub fn admitted_by(mut self, admission: &'browser Admission) -> Self {
        self.admission = Some(admission);
        self
    }

    /// Reads `url` within `deadline`, the wait for a slot included, in the live context, or
    /// in a fresh one with the parked state.
    ///
    /// # Errors
    /// Returns an error if the deadline is too far off to name, no slot frees up in time, the
    /// context cannot open, its state cannot load, or the read fails.
    pub fn read(&mut self, url: &str, deadline: Duration) -> Result<Loaded> {
        let until = deadline_after(deadline)?;
        let _slot = self.admit(until)?;
        self.read_until(url, until)
    }

    /// The live context, waking the session if it is parked: after a slot, a fresh context
    /// gets the parked cookies and localStorage, and loads the page it showed again, all
    /// within `deadline`.
    ///
    /// # Errors
    /// Returns an error if the deadline is too far off to name, no slot frees up in time, the
    /// context cannot open, its state cannot load, or the page fails.
    pub fn wake(&mut self, deadline: Duration) -> Result<&BrowserContext<'browser>> {
        let until = deadline_after(deadline)?;
        if self.live.is_none() {
            let _slot = self.admit(until)?;
            match self.url.clone() {
                Some(url) => drop(self.read_until(&url, until)?),
                None => drop(self.context(until)?),
            }
        }
        self.used = Instant::now();
        self.context(until)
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

    /// Parks the session and gives it up as a [`Parked`], for [`Parked::to_bytes`] and a
    /// [`Browser::resume`] on any machine.
    ///
    /// # Errors
    /// Returns an error if the context's state cannot be read.
    pub fn into_parked(mut self) -> Result<Parked> {
        self.park()?;
        Ok(Parked {
            context: self.context.clone(),
            state: std::mem::take(&mut self.saved),
            url: self.url.take(),
        })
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

    /// A fresh context with the parked cookies and localStorage, made and restored before
    /// `until`: the browser's calls spend the time left, as a read's do.
    fn restore(&self, until: Instant) -> Result<BrowserContext<'browser>> {
        let mut connection = self.browser.connection.clone();
        let budget = Rc::new(Budget::default());
        let limits = Limits {
            time: Some(until.saturating_duration_since(Instant::now())),
            ..Limits::default()
        };
        budget.begin(limits, self.browser.group);
        connection.spend(budget);
        let restored = self
            .browser
            .context(self.context.clone())
            .and_then(|fresh| {
                fresh.load_state(&self.saved)?;
                Ok(fresh)
            });
        connection.spend(Rc::new(Budget::default()));
        restored
    }

    /// A slot of the session's admission, if it has one, before `until`.
    fn admit(&self, until: Instant) -> Result<Option<Admitted<'browser>>> {
        self.admission
            .map(|admission| admission.enter_or_busy(until))
            .transpose()
    }

    fn read_until(&mut self, url: &str, until: Instant) -> Result<Loaded> {
        let context = self.context(until)?;
        let loaded = context.read(url, until.saturating_duration_since(Instant::now()))?;
        self.url = Some(loaded.url.clone());
        self.used = Instant::now();
        Ok(loaded)
    }

    /// The live context, or a fresh one with the parked state, restored before `until`.
    fn context(&mut self, until: Instant) -> Result<&BrowserContext<'browser>> {
        let live = match self.live.take() {
            Some(live) => live,
            None => self.restore(until)?,
        };
        Ok(self.live.insert(live))
    }
}
