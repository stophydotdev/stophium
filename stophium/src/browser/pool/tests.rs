use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use rustix::process::{Pid, Signal, getpid, kill_process};

use super::{Pool, Read, Settings};
use crate::Launch;
use crate::browser::{install, launch};
use crate::cli::testing;
use crate::net::block::Blocked;

/// How many times a page asked for `/pixel`.
static PIXELS: AtomicUsize = AtomicUsize::new(0);

fn pages(path: &str, _: u16) -> String {
    match path {
        "/slow" => thread::sleep(Duration::from_secs(4)),
        "/pixel" => {
            PIXELS.fetch_add(1, Ordering::SeqCst);
            return String::new();
        }
        "/picture" => return "<title>Picture</title><img src=/pixel>".to_owned(),
        _ => {}
    }
    "<title>Shop</title><script>document.cookie = 'sid=1'</script>".to_owned()
}

/// A switch Chromium ignores that marks the browsers of one test, so it kills only its own
/// while other tests run beside it.
const MARK: &str = "--stophium-pool-test";

fn browsers_of_this_test() -> Vec<i32> {
    let me = getpid().as_raw_nonzero().get().to_string();
    let pids = fs::read_dir("/proc").unwrap().flatten();
    let pids = pids.filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok());
    pids.filter(|pid| launch::stat(*pid, 1).as_deref() == Some(me.as_str()))
        .filter(|pid| launch::runs_with(*pid, MARK))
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
        block: Vec::new(),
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
        for pid in browsers_of_this_test() {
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
    let pool = Pool::new(Settings {
        block: Vec::new(),
        browsers: 1,
        contexts: 3,
        reserve: 0,
        ..Settings::default()
    });
    thread::scope(|scope| {
        let slow: Vec<_> = (0..3)
            .map(|_| scope.spawn(|| pool.read(&read("/slow"))))
            .collect();
        thread::sleep(Duration::from_secs(1));
        assert_eq!(pool.status().reading, 3);
        for reading in slow {
            assert!(reading.join().unwrap().is_ok());
        }
    });
    assert_eq!((pool.status().started, pool.status().open), (1, 1));

    let small = Pool::new(Settings {
        block: Vec::new(),
        retire_above: 1,
        reserve: 0,
        ..Settings::default()
    });
    for _ in 0..2 {
        assert!(small.read(&read("/")).is_ok());
    }
    assert_eq!(small.status().started, 2);
}

#[test]
fn reads_block_images_unless_they_ask_for_whole_pages_and_only_stophiums_chromium_can() {
    let site = format!("http://127.0.0.1:{}", testing::serve(pages));
    let pool = Pool::new(Settings {
        block: vec![Blocked::Images],
        reserve: 0,
        ..Settings::default()
    });
    let read = |block| Read {
        url: format!("{site}/picture"),
        block,
        deadline: Duration::from_secs(20),
        ..Read::default()
    };
    let whole = pool.read(&read(false)).unwrap();
    assert!(whole.page.html.contains("<title>Picture</title>"));
    let fetched = PIXELS.load(Ordering::SeqCst);
    assert!(fetched > 0);
    let given = std::env::var_os("STOPHIUM_CHROME").map(PathBuf::from);
    let chrome = install::chrome(given.as_deref()).unwrap();
    match (launch::can_block(&chrome), pool.read(&read(true))) {
        (Ok(()), Ok(blocked)) => {
            assert!(blocked.page.html.contains("<title>Picture</title>"));
            assert_eq!(PIXELS.load(Ordering::SeqCst), fetched);
        }
        (Err(_), Err(refused)) => assert!(refused.message.contains("libstophium_block")),
        (can, read) => panic!("{can:?} {:?}", read.map(|outcome| outcome.page)),
    }
}
