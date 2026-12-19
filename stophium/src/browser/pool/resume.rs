//! Sessions with nothing kept between commands: each command wakes the parked session on any
//! of the pool's browsers, does its read, and parks it again as bytes for the caller to keep,
//! so the machine that served it can stop, and the next command can go to another.

#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use super::Pool;
use crate::browser::{Browser, Loaded, Parked, Read};
use crate::failure::{Code, Failure, Result};
use crate::net::proxy::Bytes;

impl Pool {
    /// Wakes `parked` on one of the pool's browsers, reads `url`, or the page it showed when
    /// `None`, and parks it again, all within `deadline`. Returns the page and the session's
    /// new parked form, its cookies and localStorage as the read left them.
    ///
    /// # Errors
    /// Returns `busy` at once when the machine has no CPU slot or memory for the wake, for the
    /// caller to send it to another machine as an HTTP 503; `usage` when there is no page to
    /// read; and as [`Pool::read`] otherwise.
    pub fn resume(
        &self,
        parked: &Parked,
        url: Option<&str>,
        deadline: Duration,
    ) -> Result<(Loaded, Parked)> {
        let nowhere = || Failure::new(Code::Usage, "the session has no page to read yet");
        let url = url.or(parked.url.as_deref()).ok_or_else(nowhere)?;
        let read = Read {
            deadline,
            ..Read::default()
        };
        self.on_browser(&read, true, |browser, until| {
            wake(browser, parked, url, until)
        })
    }
}

/// Makes the parked session's context on `browser`, gives it its state, reads `url`, and
/// parks the session again, before `until`.
fn wake(browser: &Browser, parked: &Parked, url: &str, until: Instant) -> Result<(Loaded, Parked)> {
    let context = browser.context(parked.context.clone())?;
    context.load_state(&parked.state)?;
    let left = until.saturating_duration_since(Instant::now());
    let (page, state) = context.read_with(url, left, true)?;
    let next = Parked {
        context: parked.context.clone(),
        state: state.unwrap_or_default(),
        url: Some(page.url.clone()),
    };
    let _carried: Bytes = context.close();
    Ok((page, next))
}
