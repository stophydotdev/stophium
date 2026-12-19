use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, getpid, kill_process};

use super::Admission;
use super::{Pool, Read, Settings};
use crate::Launch;
use crate::cli::testing;

fn pages(path: &str, _: u16) -> String {
    if path == "/slow" {
        thread::sleep(Duration::from_secs(4));
    }
    if path == "/hangs" {
        return "<title>Wait</title><script>fetch('/slow')</script>".to_owned();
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
        warm: false,
        launch: Launch {
            args: vec![MARK.to_owned()],
            ..Launch::default()
        },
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
        warm: false,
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
        warm: false,
        retire_above: Some(1),
        reserve: 0,
        ..Settings::default()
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
fn a_hung_idle_browser_is_replaced_before_a_read_takes_it() {
    let (pool, read) = marked_pool(HANG);
    assert!(pool.read(&read).is_ok());
    let hung = stop(HANG);
    let started = Instant::now();
    let replaced = pool.read(&read);
    let took = started.elapsed();
    resume(&hung);
    assert!(replaced.is_ok(), "{:?}", replaced.err());
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert_eq!(pool.status().started, 2);
}

/// Marks the browser one test suspends and resumes, as Fly suspends an idle machine.
const SUSPEND: &str = "--stophium-pool-test-suspends-this";

#[test]
fn a_browser_suspended_and_resumed_serves_the_next_read() {
    let (pool, read) = marked_pool(SUSPEND);
    assert!(pool.read(&read).is_ok());
    let suspended = stop(SUSPEND);
    thread::sleep(Duration::from_secs(3));
    resume(&suspended);
    assert!(pool.read(&read).is_ok());
    assert_eq!((pool.status().started, pool.status().open), (1, 1));
}

/// A pool of one browser launched with `mark`, and a read of a small page.
fn marked_pool(mark: &str) -> (Pool, Read) {
    let site = format!("http://127.0.0.1:{}", testing::serve(pages));
    let pool = Pool::new(Settings {
        warm: false,
        launch: Launch {
            args: vec![mark.to_owned()],
            ..Launch::default()
        },
        browsers: 1,
        reserve: 0,
        ..Settings::default()
    });
    let read = Read {
        url: format!("{site}/"),
        deadline: Duration::from_secs(20),
        ..Read::default()
    };
    (pool, read)
}

/// Stops every browser marked `mark` with SIGSTOP, and returns them.
fn stop(mark: &str) -> Vec<Pid> {
    let stopped: Vec<Pid> = marked_browsers_of_this_process(mark)
        .into_iter()
        .filter_map(Pid::from_raw)
        .collect();
    for pid in &stopped {
        kill_process(*pid, Signal::STOP).unwrap();
    }
    stopped
}

fn resume(stopped: &[Pid]) {
    for pid in stopped {
        kill_process(*pid, Signal::CONT).ok();
    }
}

/// Marks the browser whose renderers one test kills.
const CRASH: &str = "--stophium-pool-test-crashes-this";

#[test]
fn a_crashed_renderer_fails_its_read_at_once_and_keeps_the_browser() {
    let site = format!("http://127.0.0.1:{}", testing::serve(pages));
    let pool = Pool::new(Settings {
        warm: false,
        launch: Launch {
            args: vec![CRASH.to_owned()],
            ..Launch::default()
        },
        browsers: 1,
        reserve: 0,
        ..Settings::default()
    });
    let read = |path: &str| Read {
        url: format!("{site}{path}"),
        deadline: Duration::from_secs(20),
        ..Read::default()
    };
    assert!(pool.read(&read("/")).is_ok());
    let browser = marked_browsers_of_this_process(CRASH)[0].to_string();
    let started = Instant::now();
    let failed = thread::scope(|scope| {
        let slow = scope.spawn(|| pool.read(&read("/hangs")));
        thread::sleep(Duration::from_millis(1500));
        let pids = fs::read_dir("/proc").unwrap().flatten();
        let pids = pids.filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok());
        let in_group = |pid: &i32| crate::browser::launch::stat(*pid, 2) == Some(browser.clone());
        let renderers = pids
            .filter(in_group)
            .filter(|pid| crate::browser::launch::runs_with(*pid, "--type=renderer"));
        for pid in renderers.filter_map(Pid::from_raw) {
            kill_process(pid, Signal::KILL).ok();
        }
        slow.join().unwrap()
    });
    let failure = failed.err().unwrap();
    assert_eq!(failure.code, crate::failure::Code::Crashed, "{failure}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert!(pool.read(&read("/")).is_ok());
    assert_eq!(pool.status().started, 1);
}

#[test]
fn a_browser_that_cannot_start_fails_the_read_fast_with_launch() {
    let pool = Pool::new(Settings {
        warm: false,
        launch: Launch {
            chrome: Some("/bin/false".into()),
            block: Vec::new(),
            ..Launch::default()
        },
        reserve: 0,
        ..Settings::default()
    });
    let started = Instant::now();
    let read = Read {
        url: "http://127.0.0.1:9/".to_owned(),
        deadline: Duration::from_secs(20),
        ..Read::default()
    };
    let failure = pool.read(&read).err().unwrap();
    assert_eq!(failure.code, crate::failure::Code::Launch, "{failure}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_deadline_too_far_off_to_name_fails_as_usage_instead_of_panicking() {
    let pool = Pool::new(Settings {
        warm: false,
        ..Settings::default()
    });
    let read = Read {
        url: "http://127.0.0.1:9/".to_owned(),
        deadline: Duration::MAX,
        ..Read::default()
    };
    let failure = pool.read(&read).err().unwrap();
    assert_eq!(failure.code, crate::failure::Code::Usage, "{failure}");
}

#[test]
fn work_whose_memory_outlasts_it_waits_for_room_even_alone() {
    let full = Admission::with_slots(3, 0, u64::MAX);
    let soon = || Instant::now() + Duration::from_millis(300);
    drop(full.enter(soon()).unwrap());
    let started = Instant::now();
    let refused = full
        .enter_or_busy(Instant::now() + Duration::from_secs(20))
        .err()
        .unwrap();
    assert_eq!(refused.code, crate::failure::Code::Busy, "{refused}");
    assert!(refused.to_string().contains("no memory"), "{refused}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(full.reading(), 0);
}

#[test]
fn a_warm_pool_launches_its_browser_before_the_first_read() {
    let pool = Pool::new(Settings {
        browsers: 1,
        reserve: 0,
        ..Settings::default()
    });
    let started = Instant::now();
    while pool.status().open == 0 && started.elapsed() < Duration::from_secs(20) {
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!((pool.status().started, pool.status().reading), (1, 0));
}
