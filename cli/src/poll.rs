//! Waiting by asking again: every loop that sleeps between checks goes through [`until`].

use std::thread;
use std::time::{Duration, Instant};

use crate::failure::{Code, Failure, Result};

/// Asks `check` now and then every `every` until it gives a value, for at most `limit`, the
/// last time as `limit` passes. `None` when it never did. `Duration::MAX` asks forever.
pub(crate) fn until<T>(
    limit: Duration,
    every: Duration,
    mut check: impl FnMut() -> Option<T>,
) -> Option<T> {
    let deadline = Instant::now().checked_add(limit);
    loop {
        if let Some(value) = check() {
            return Some(value);
        }
        let left = deadline.map_or(every, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        });
        if left.is_zero() {
            return None;
        }
        thread::sleep(every.min(left));
    }
}

/// [`until`] for a check that can fail, which stops at its first failure. Fails with `timeout`
/// once `limit` passes, with `what` as the message: the check may have acted meanwhile.
pub(crate) fn wait<T>(
    limit: Duration,
    every: Duration,
    what: &str,
    mut check: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    until(limit, every, || check().transpose())
        .unwrap_or_else(|| Err(Failure::maybe_ran(Code::Timeout, what)))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{until, wait};
    use crate::failure::{Code, Failure, Ran};

    #[test]
    fn checks_until_a_value_a_failure_or_the_limit() {
        let mut asked = 0;
        let found = until(Duration::from_secs(5), Duration::from_millis(1), || {
            asked += 1;
            (asked == 3).then_some(asked)
        });
        assert_eq!(found, Some(3));

        let started = Instant::now();
        let never = until(Duration::from_millis(30), Duration::from_millis(5), || {
            None::<()>
        });
        assert_eq!(never, None);
        assert!(started.elapsed() >= Duration::from_millis(30));

        let late = wait(Duration::ZERO, Duration::from_secs(1), "the page", || {
            Ok(None::<()>)
        });
        let late = late.unwrap_err();
        assert_eq!(
            (late.code, late.ran, late.message.as_str()),
            (Code::Timeout, Ran::Maybe, "the page")
        );
        let failed = wait(
            Duration::from_secs(5),
            Duration::from_millis(1),
            "x",
            || Err::<Option<()>, _>(Failure::new(Code::NoTab, "gone")),
        );
        assert_eq!(failed.unwrap_err().code, Code::NoTab);
    }
}
