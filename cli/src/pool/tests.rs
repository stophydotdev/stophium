mod shared;

use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitOptions, kill_process_group, waitpid};
use serde_json::json;

use super::{Lease, Options, Pool, state};
use crate::poll;
use crate::testing::{data_url, serve};

/// A pool on `STOPHIUM_CHROME` with room for slow starts on a busy machine and no load ceiling.
fn options() -> Options {
    Options {
        launch_timeout: Duration::from_secs(30),
        open_timeout: Duration::from_secs(30),
        max_memory: None,
        max_cpu: None,
        ..Options::default()
    }
}

/// Waits until `count` browsers are open.
fn open_browsers(pool: &Pool, count: usize) {
    let every = Duration::from_millis(50);
    let open = poll::until(Duration::from_secs(30), every, || {
        (pool.browsers() == count).then_some(())
    });
    assert!(
        open.is_some(),
        "{} browsers open, not {count}",
        pool.browsers()
    );
}

/// Sets a `job` cookie from the query and shows the page's cookies; `/blocked` answers 403,
/// `/challenge` shows Cloudflare's challenge title, and `/cleared` shows it with 403, then
/// moves on to `/moved`, which puts `/cleared` back in the address bar.
fn pages(path: &str, _: u16) -> String {
    let page = match path {
        "/blocked" => "HTTP/1.1 403 Forbidden\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno",
        "/challenge" => "<title>Just a moment...</title>",
        "/cleared" => {
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n\
             <title>Just a moment...</title><script>setTimeout(() => \
             location.replace('/moved'), 1000)</script>"
        }
        "/moved" => "<script>history.replaceState(null, '', '/cleared')</script>",
        _ => {
            "<p id=out></p><script>if (location.search) document.cookie = 'job=' + \
             location.search.slice(1); out.textContent = document.cookie || 'none'</script>"
        }
    };
    page.to_owned()
}

#[test]
fn jobs_fill_a_browser_then_open_another_wait_at_the_cap_and_idle_browsers_close() {
    let pool = Pool::new(Options {
        browsers: 2,
        contexts: 2,
        wait_timeout: Duration::from_secs(10),
        idle: Duration::from_secs(2),
        ..options()
    })
    .unwrap();
    let shared = |_: &(dyn Send + Sync)| {};
    shared(&pool);
    let mut leases: Vec<Lease<'_>> = ["a", "b", "c", "d"]
        .into_iter()
        .map(|key| pool.lease(key).unwrap())
        .collect();
    let browsers: Vec<u64> = leases.iter().map(|lease| lease.slot.browser).collect();
    assert!(browsers[0] == browsers[1] && browsers[2] == browsers[3]);
    assert_ne!(browsers[1], browsers[2]);
    assert_eq!(pool.browsers(), 2);

    let started = Instant::now();
    let full = pool.lease("e").err().unwrap();
    assert_eq!(full.code(), "stophium.timeout");
    assert!(started.elapsed() >= Duration::from_secs(10));
    for (lease, text) in leases.iter().zip(["a", "b", "c", "d"]) {
        lease
            .run(["open", &data_url(&format!("<p id=out>{text}</p>"))])
            .unwrap();
    }
    let read = |lease: &Lease<'_>| lease.run(["get", "text", "#out"]).unwrap().text;
    assert_eq!(
        leases.iter().map(read).collect::<Vec<_>>(),
        ["a", "b", "c", "d"]
    );
    let outside = leases[0]
        .run(["--context", "j2", "get", "url"])
        .err()
        .unwrap();
    assert_eq!(outside.code(), "stophium.usage");

    drop(leases.pop());
    assert_eq!(pool.lease("e").unwrap().slot.browser, browsers[3]);
    drop(leases);
    open_browsers(&pool, 0);
}

#[test]
fn a_browser_retires_after_its_jobs_and_once_lost() {
    let site = format!("http://127.0.0.1:{}", serve(pages));
    let pool = Pool::new(Options {
        jobs: 2,
        ..options()
    })
    .unwrap();
    let first = pool.lease("a").unwrap();
    first.run(["open", &format!("{site}/?kept")]).unwrap();
    let (browser, persona) = (first.slot.browser, first.slot.persona.clone());
    drop(first);
    let second = pool.lease("a").unwrap();
    assert_eq!(second.slot.browser, browser);
    drop(second);
    let third = pool.lease("a").unwrap();
    assert_ne!(third.slot.browser, browser);
    assert!(
        third.slot.persona == persona,
        "a new browser shows the identity's persona"
    );
    third.run(["open", &site]).unwrap();
    let shown = third.run(["get", "text", "#out"]).unwrap().text;
    assert_eq!(
        shown, "job=kept",
        "the identity's cookies outlive its browser"
    );
    open_browsers(&pool, 1);

    let session = state::session(third.slot.browser);
    let pid = pool.shared.store.load(&session).unwrap().unwrap().pid;
    kill_process_group(Pid::from_raw(pid).unwrap(), Signal::KILL).unwrap();
    let every = Duration::from_millis(10);
    let lost = poll::until(Duration::from_secs(10), every, || {
        third.run(["get", "url"]).err()
    });
    for code in [
        lost.unwrap(),
        third.run(["open", "about:blank"]).err().unwrap(),
    ]
    .map(|lost| lost.code())
    {
        assert!(
            ["stophium.connection", "stophium.no_session"].contains(&code),
            "{code}"
        );
    }
    let record = pool.shared.store.load(&session).unwrap();
    assert_eq!(
        record.map(|record| record.pid),
        Some(pid),
        "no browser starts in place of a pool's, and only the reaper removes its files"
    );
    drop(third);
    open_browsers(&pool, 0);
    let reaped = waitpid(Pid::from_raw(pid), WaitOptions::NOHANG);
    assert_eq!(
        reaped.err(),
        Some(Errno::CHILD),
        "the pool reaps the browsers it closes"
    );
}

#[test]
fn a_start_or_open_that_runs_late_fails_and_a_start_keeps_to_the_jobs_wait() {
    let late = Duration::from_millis(1);
    let slow = Pool::new(Options {
        launch_timeout: late,
        ..options()
    })
    .unwrap();
    let failure = slow.lease("a").err().unwrap();
    assert_eq!(failure.code(), "stophium.launch", "{failure}");
    open_browsers(&slow, 0);
    let hurried = Pool::new(Options {
        wait_timeout: late,
        ..options()
    })
    .unwrap();
    let started = Instant::now();
    assert_eq!(hurried.lease("a").err().unwrap().code(), "stophium.timeout");
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "a start keeps to the job's wait"
    );
    let stuck = Pool::new(Options {
        open_timeout: late,
        ..options()
    })
    .unwrap();
    let killed = stuck.lease("a").err().unwrap();
    assert_eq!(killed.code(), "stophium.connection", "{killed}");
    open_browsers(&stuck, 0);
    let flags = ["--user-data-dir", "kept"].map(str::to_owned).to_vec();
    let kept = Pool::new(Options { flags, ..options() });
    assert_eq!(kept.err().unwrap().code(), "stophium.usage");
}

#[test]
fn an_identity_keeps_its_cookies_and_browser_until_blocks_retire_it() {
    let site = format!("http://127.0.0.1:{}", serve(pages));
    let pool = Pool::new(Options {
        max_errors: 2.0,
        ..options()
    })
    .unwrap();
    let shown = |lease: &Lease<'_>, path: &str| {
        lease.run(["open", &format!("{site}{path}")]).unwrap();
        lease.run(["get", "text", "#out"]).unwrap().text
    };
    let first = pool.lease("shop").unwrap();
    assert_eq!(shown(&first, "/?visit"), "job=visit");
    let (browser, persona) = (first.slot.browser, first.slot.persona.clone());
    drop(first);
    let other = pool.lease("other").unwrap();
    assert_eq!(shown(&other, "/"), "none");
    let again = pool.lease("shop").unwrap();
    assert_eq!(shown(&again, "/"), "job=visit");
    assert_eq!(again.slot.browser, browser);
    drop((again, other));

    let cleared = pool.lease("shop").unwrap();
    let through = ["open", "--challenge-wait", "5s", &format!("{site}/cleared")];
    let landed = cleared.run(through).unwrap().json;
    let seen = (&landed["url"], &landed["status"]);
    assert_eq!(seen, (&json!(format!("{site}/cleared")), &json!(200)));
    drop(cleared);

    let blocked = pool.lease("shop").unwrap();
    let opened = blocked.run(["open", &format!("{site}/blocked")]).unwrap();
    assert_eq!(opened.json["status"], 403);
    drop(blocked);
    let challenged = pool.lease("shop").unwrap();
    let wait = [
        "open",
        "--challenge-wait",
        "100ms",
        &format!("{site}/challenge"),
    ];
    assert_eq!(
        challenged.run(wait).err().unwrap().code(),
        "stophium.challenged"
    );
    drop(challenged);

    let fresh = pool.lease("shop").unwrap();
    assert_eq!(shown(&fresh, "/"), "none");
    assert_ne!(fresh.slot.browser, browser);
    assert!(
        fresh.slot.persona != persona,
        "a new device seed for a new identity"
    );
}

#[test]
fn jobs_in_one_browser_record_only_their_own_requests_and_keep_off_browser_wide_commands() {
    let site = format!("http://127.0.0.1:{}", serve(pages));
    let pool = Pool::new(options()).unwrap();
    let (a, b) = (pool.lease("a").unwrap(), pool.lease("b").unwrap());
    assert_eq!(a.slot.browser, b.slot.browser);
    b.run(["open", &site]).unwrap();
    let records = |lease: &Lease<'_>| lease.held.within.as_ref().unwrap().job.records();
    assert!(!records(&b), "no recorder for a job that did not ask");
    a.run(["--capture", "*?*", "open", &format!("{site}/?a")])
        .unwrap();
    let opened = ["--capture", "*?*", "tab", "new", &format!("{site}/?b")];
    b.run(opened).unwrap();
    let captured = |lease: &Lease<'_>| {
        let requests = lease.run(["network", "requests"]).unwrap().json;
        let urls = requests.as_array().unwrap().iter();
        urls.map(|entry| entry["url"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(captured(&a), [format!("{site}/?a")]);
    assert_eq!(captured(&b), [format!("{site}/?b")]);
    for refused in [
        &["sessions"][..],
        &["close"],
        &["set", "headers"],
        &["network", "unroute"],
        &["auth", "delete", "shop"],
    ] {
        let failure = a.run(refused.iter().copied()).err().unwrap();
        assert_eq!(failure.code(), "stophium.usage", "{refused:?}");
    }
}

#[test]
fn a_second_job_of_an_identity_waits_for_the_first_and_never_shows_a_persona_it_retired() {
    let site = format!("http://127.0.0.1:{}", serve(pages));
    let pool = Pool::new(Options {
        contexts: 1,
        max_errors: 1.0,
        ..options()
    })
    .unwrap();
    let first = pool.lease("shop").unwrap();
    first.run(["open", &format!("{site}/blocked")]).unwrap();
    let retired = first.slot.persona.clone();
    thread::scope(|scope| {
        let second = scope.spawn(|| pool.lease("shop").unwrap().slot.persona.clone());
        thread::sleep(Duration::from_millis(500));
        drop(first);
        let second = second.join().unwrap();
        assert!(second != retired, "the second job shows a retired persona");
    });
}

#[test]
fn an_idle_browser_of_another_identity_makes_room_for_a_job_at_the_cap() {
    let pool = Pool::new(Options {
        browsers: 1,
        jobs: 2,
        idle: Duration::from_mins(1),
        wait_timeout: Duration::from_secs(20),
        ..options()
    })
    .unwrap();
    for key in ["a", "a", "b"] {
        drop(pool.lease(key).unwrap());
    }
    let again = pool.lease("a").unwrap();
    assert_eq!(pool.browsers(), 1);
    drop(again);
}
