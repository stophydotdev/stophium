use std::fs;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use rustix::process::{Pid, Signal, getpid, kill_process};

use super::{Pool, Read, Settings};
use crate::cli::testing;

fn pages(path: &str, _: u16) -> String {
    if path == "/slow" {
        thread::sleep(Duration::from_secs(4));
    }
    "<title>Shop</title><script>document.cookie = 'sid=1'</script>".to_owned()
}

/// Held by each test here, as one kills every browser this process started.
static ALONE: Mutex<()> = Mutex::new(());

fn browsers_of_this_process() -> Vec<i32> {
    let me = getpid().as_raw_nonzero().get().to_string();
    let pids = fs::read_dir("/proc").unwrap().flatten();
    let pids = pids.filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok());
    pids.filter(|pid| crate::browser::launch::stat(*pid, 1).as_deref() == Some(me.as_str()))
        .collect()
}

#[test]
fn a_browser_retires_after_its_reads_and_one_killed_mid_read_is_replaced() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let site = format!("http://127.0.0.1:{}", testing::serve(pages));
    let pool = Pool::new(Settings {
        browsers: 1,
        retire_after: 2,
        reserve: 0,
        ..Settings::default()
    });
    let read = |path: &str| Read {
        url: format!("{site}{path}"),
        deadline: Duration::from_secs(20),
        ..Read::default()
    };
    for _ in 0..3 {
        let outcome = pool.read(&read("/")).unwrap();
        assert!(outcome.page.html.contains("<title>Shop</title>"));
        assert_eq!(outcome.state.cookies[0].name, "sid");
    }
    assert_eq!(pool.status().started, 2);

    thread::scope(|scope| {
        let slow = scope.spawn(|| pool.read(&read("/slow")));
        thread::sleep(Duration::from_secs(1));
        for pid in browsers_of_this_process() {
            kill_process(Pid::from_raw(pid).unwrap(), Signal::KILL).ok();
        }
        assert!(slow.join().unwrap().is_err());
    });
    assert!(pool.read(&read("/")).is_ok());
    assert_eq!((pool.status().started, pool.status().reading), (3, 0));
}

#[test]
fn one_browser_runs_many_reads_at_once_and_retires_once_it_grows_too_big() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let site = format!("http://127.0.0.1:{}", testing::serve(pages));
    let read = |path: &str| Read {
        url: format!("{site}{path}"),
        deadline: Duration::from_secs(20),
        ..Read::default()
    };
    let shared = Pool::new(Settings {
        browsers: 1,
        contexts: 3,
        reserve: 0,
        ..Settings::default()
    });
    thread::scope(|scope| {
        let slow: Vec<_> = (0..3)
            .map(|_| scope.spawn(|| shared.read(&read("/slow"))))
            .collect();
        thread::sleep(Duration::from_secs(2));
        assert_eq!(shared.status().reading, 3);
        for running in slow {
            let outcome = running.join().unwrap();
            assert!(outcome.is_ok(), "{:?}", outcome.err());
        }
    });
    assert_eq!((shared.status().started, shared.status().open), (1, 1));

    let small = Pool::new(Settings {
        retire_above: 1,
        reserve: 0,
        ..Settings::default()
    });
    for _ in 0..2 {
        assert!(small.read(&read("/")).is_ok());
    }
    assert_eq!((small.status().started, small.status().open), (2, 0));
}
