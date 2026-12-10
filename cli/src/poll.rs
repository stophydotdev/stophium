//! Waiting by asking again: every loop that sleeps between checks goes through [`until`].
//! [`exit`] waits for a process to end without asking, where the kernel can tell.

use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::Pid;

use crate::failure::{Code, Failure, Result};

/// Blocks until the process `pid` exits or `wake` has something to read, then returns once
/// `gone` agrees or nothing more can wake it. Linux sleeps on a pidfd and `wake`, with no timer;
/// elsewhere, or on a kernel without pidfds, [`until`] asks `gone` every `every`.
pub(crate) fn exit(
    pid: Pid,
    wake: Option<&UnixStream>,
    every: Duration,
    mut gone: impl FnMut() -> bool,
) {
    #[cfg(target_os = "linux")]
    if let Ok(exited) = rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()) {
        use std::os::fd::AsFd;

        use rustix::event::{PollFd, PollFlags, poll};
        let wakes = [Some(exited.as_fd()), wake.map(AsFd::as_fd)]
            .into_iter()
            .flatten();
        let mut fds: Vec<_> = wakes
            .map(|fd| PollFd::from_borrowed_fd(fd, PollFlags::IN))
            .collect();
        while !gone() && poll(&mut fds, None) == Err(rustix::io::Errno::INTR) {}
        return;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (pid, wake);
    until(Duration::MAX, every, || gone().then_some(()));
}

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
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use rustix::process::Pid;

    use super::{exit, until, wait};
    use crate::failure::{Code, Failure, Ran};

    #[test]
    fn exit_returns_once_the_process_ends_or_a_wake_says_to_stop() {
        let mut child = Command::new("sleep").arg("0.3").spawn().unwrap();
        let started = Instant::now();
        exit(
            Pid::from_child(&child),
            None,
            Duration::from_secs(5),
            || child.try_wait().unwrap().is_some(),
        );
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(250) && took < Duration::from_secs(4));

        let mut sleeper = Command::new("sleep").arg("30").spawn().unwrap();
        let (wake, mut woken) = UnixStream::pair().unwrap();
        let stop = &AtomicBool::new(false);
        let waker = move || {
            thread::sleep(Duration::from_millis(100));
            stop.store(true, Ordering::SeqCst);
            woken.write_all(&[1]).unwrap();
        };
        let asked = Instant::now();
        thread::scope(|scope| {
            scope.spawn(waker);
            exit(
                Pid::from_child(&sleeper),
                Some(&wake),
                Duration::from_secs(5),
                || stop.load(Ordering::SeqCst),
            );
        });
        assert!(asked.elapsed() < Duration::from_secs(4));
        sleeper.kill().unwrap();
        sleeper.wait().unwrap();
    }

    #[test]
    fn checks_until_a_value_a_failure_or_the_limit() {
        let ms = Duration::from_millis;
        let mut asked = 0;
        let mut third = || {
            asked += 1;
            (asked == 3).then_some(asked)
        };
        assert_eq!(until(ms(5000), ms(1), &mut third), Some(3));
        let started = Instant::now();
        assert_eq!(until(ms(30), ms(5), || None::<()>), None);
        assert!(started.elapsed() >= ms(30));

        let late = wait(ms(0), ms(1000), "the page", || Ok(None::<()>)).unwrap_err();
        let late = (late.code, late.ran, late.message.as_str());
        assert_eq!(late, (Code::Timeout, Ran::Maybe, "the page"));
        let gone = || Err::<Option<()>, _>(Failure::new(Code::NoTab, "gone"));
        assert_eq!(
            wait(ms(5000), ms(1), "x", gone).unwrap_err().code,
            Code::NoTab
        );
    }
}
