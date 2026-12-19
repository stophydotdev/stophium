//! Getting a read onto a pooled browser: admission, a slot on a browser, a connection that
//! spends the read's deadline, and retiring a browser the read lost.

use std::rc::Rc;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::{Manager, Pool, manager};
use crate::browser::limit::{Budget, Limits, deadline_after};
use crate::browser::{Browser, Read};
use crate::failure::{Code, Failure, Result};

/// How long a read waits on r2d2 for a browser before it looks for a failed launch.
const LEND_STEP: Duration = Duration::from_secs(1);

impl Pool {
    /// Runs `work` on a pooled browser for `read`'s device before its deadline: after
    /// admission, which answers `busy` at once for a `wake` on a full machine, and with the
    /// browser's calls spending the deadline. A browser lost on the way retires.
    pub(super) fn on_browser<T>(
        &self,
        read: &Read,
        wake: bool,
        work: impl FnOnce(&Browser, Instant) -> Result<T>,
    ) -> Result<T> {
        let until = deadline_after(read.deadline)?;
        let _admitted = if wake {
            self.room.enter_or_busy(until)?
        } else {
            self.room.enter(until)?
        };
        let browsers = self.browsers(read)?;
        let mut pooled = self.lend(&browsers, until)?;
        pooled.browser.served.fetch_add(1, Ordering::SeqCst);
        let running = &pooled.browser;
        let memory = self.settings.launch.memory;
        let done =
            Browser::connect(&running.ws_url, running.group, memory, until).and_then(|browser| {
                let budget = Rc::new(Budget::default());
                let limits = Limits {
                    time: Some(until.saturating_duration_since(Instant::now())),
                    ..Limits::default()
                };
                budget.begin(limits, running.group);
                browser.connection.clone().spend(budget);
                work(&browser, until)
            });
        if let Err(failure) = &done {
            pooled.lost = matches!(failure.code, Code::Connection | Code::Limit)
                || (failure.code == Code::Timeout && !manager::answers(&running.ws_url));
        }
        done
    }

    /// A slot on one of `browsers` before `until`. Fails with `launch` as soon as a browser
    /// failed to start during the wait, rather than at the deadline: r2d2 keeps retrying with
    /// its own backoff, and a read that waits on it would only report a timeout.
    fn lend(
        &self,
        browsers: &r2d2::Pool<Manager>,
        until: Instant,
    ) -> Result<r2d2::PooledConnection<Manager>> {
        let asked = Instant::now();
        let step = || {
            until
                .saturating_duration_since(Instant::now())
                .min(LEND_STEP)
        };
        loop {
            match browsers.get_timeout(step()) {
                Ok(pooled) => return Ok(pooled),
                Err(error) => self.give_up(asked, until, &error)?,
            }
        }
    }

    /// Fails a read waiting since `asked` for a browser once one failed to start since, or
    /// once `until` is too near for another wait.
    fn give_up(&self, asked: Instant, until: Instant, error: &r2d2::Error) -> Result<()> {
        let failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, why)) = failed.as_ref().filter(|(at, _)| *at >= asked) {
            return Err(Failure::new(Code::Launch, why.clone()));
        }
        if until.saturating_duration_since(Instant::now()).is_zero() {
            let message = format!("no browser free before the deadline: {error}");
            return Err(Failure::new(Code::Timeout, message));
        }
        Ok(())
    }
}
