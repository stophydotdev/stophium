use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, getpid, kill_process};

use super::Admission;
use super::{Pool, Read, Settings};
use crate::Launch;
use crate::cli::testing;

/// Pool settings that block nothing: CI runs stock Chromium, which cannot block.
fn unblocked() -> Settings {
    Settings {
        launch: Launch::default(),
        ..Settings::default()
    }
}

fn pages(path: &str, _: u16) -> String {
    if path == "/slow" {
        thread::sleep(Duration::from_secs(4));
    }
    "<title>Shop</title><script>document.cookie = 'sid=1'</script>".to_owned()
}

/// A switch Chromium ignores, which marks the browsers one test may kill, as tests share
/// this process with browsers of their own.
const MARK: &str = "--stophium-pool-test-kills-this";

/// Marks the browser one test stops, so it hangs.
const HANG: &str = "--stophium-pool-test-hangs-this";

fn marked_browsers_of_this_process(mark: &str) -> Vec<i32> {
    let me = getpid().as_raw_nonzero().get().to_string();
    let pids = fs::read_dir("/proc").unwrap().flatten();
    let pids = pids.filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok());
    pids.filter(|pid| crate::browser::launch::stat(*pid, 1).as_deref() == Some(me.as_str()))
        .filter(|pid| crate::browser::launch::runs_with(*pid, mark))
        .collect()
}

#[test]
fn a_browser_retires_after_its_reads_and_one_killed_mid_read_is_replaced() {
    let site = format!("http://127.0.0.1:{}", testing::serve(pages));
    let pool = Pool::new(Settings {
        launch: Launch {
            args: vec![MARK.to_owned()],
            ..Launch::default()
        },
        browsers: 1,
        retire_after: 2,
        reserve: 0,
        ..unblocked()
    });
    let read = |path: &str| Read {
        url: format!("{site}{path}"),
        deadline: Duration::from_secs(20),
        ..Read::default()
    };
    for _ in 0..3 {
        let asked = Read {
            state: true,
            ..read("/")
        };
        let outcome = pool.read(&asked).unwrap();
        assert!(outcome.page.html.contains("<title>Shop</title>"));
        assert_eq!(outcome.state.unwrap().cookies[0].name, "sid");
    }
    assert_eq!(pool.status().started, 2);

    thread::scope(|scope| {
        let slow = scope.spawn(|| pool.read(&read("/slow")));
        thread::sleep(Duration::from_secs(1));
        for pid in marked_browsers_of_this_process(MARK) {
            kill_process(Pid::from_raw(pid).unwrap(), Signal::KILL).ok();
        }
        assert!(slow.join().unwrap().is_err());
    });
    assert!(pool.read(&read("/")).is_ok());
    assert_eq!((pool.status().started, pool.status().reading), (3, 0));
}

#[test]
fn one_browser_runs_many_reads_at_once_and_retires_once_it_grows_too_big() {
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
        ..unblocked()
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
        retire_above: Some(1),
        reserve: 0,
        ..unblocked()
    });
    for _ in 0..2 {
        assert!(small.read(&read("/")).is_ok());
    }
    assert_eq!((small.status().started, small.status().open), (2, 0));
}

#[test]
fn reads_past_the_cpu_slots_wait_and_time_out_saying_why() {
    let room = Admission::with_slots(2, 0, 0);
    let soon = || Instant::now() + Duration::from_millis(300);
    let first = room.enter(soon()).unwrap();
    let _second = room.enter(soon()).unwrap();
    let third = room.enter(soon()).err().unwrap();
    assert!(third.to_string().contains("no CPU slot"), "{third}");
    drop(first);
    assert!(room.enter(soon()).is_ok());
    assert_eq!(room.reading(), 1);
}

#[test]
fn a_finished_read_gives_its_memory_reservation_back_at_once() {
    let room = Admission::with_slots(4, 1 << 20, 0);
    let soon = || Instant::now() + Duration::from_millis(300);
    let kept = room.enter(soon()).unwrap();
    drop(room.enter(soon()).unwrap());
    drop(room.enter(soon()).unwrap());
    assert_eq!(room.warming(), 1);
    drop(kept);
    assert_eq!(room.warming(), 0);
}

#[test]
fn a_hung_browser_fails_its_read_by_the_deadline_and_retires() {
    let site = format!("http://127.0.0.1:{}", testing::serve(pages));
    let pool = Pool::new(Settings {
        launch: Launch {
            args: vec![HANG.to_owned()],
            ..Settings::default().launch
        },
        browsers: 1,
        reserve: 0,
        ..Settings::default()
    });
    let read = |deadline: u64| Read {
        url: format!("{site}/"),
        deadline: Duration::from_secs(deadline),
        ..Read::default()
    };
    assert!(pool.read(&read(20)).is_ok());
    let hung: Vec<Pid> = marked_browsers_of_this_process(HANG)
        .into_iter()
        .filter_map(Pid::from_raw)
        .collect();
    for pid in &hung {
        kill_process(*pid, Signal::STOP).unwrap();
    }
    let started = Instant::now();
    assert!(pool.read(&read(3)).is_err());
    let took = started.elapsed();
    for pid in &hung {
        kill_process(*pid, Signal::CONT).ok();
    }
    assert!(took < Duration::from_secs(9), "{took:?}");
    assert!(pool.read(&read(20)).is_ok());
    assert_eq!(pool.status().started, 2);
}
