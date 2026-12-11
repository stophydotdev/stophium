//! What jobs share: a browser's watch, a persona, and a browser that stops answering or runs
//! late.

use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::net::{Shutdown, shutdown};
use rustix::process::{Pid, Signal, WaitOptions, kill_process_group, waitpid};
use rustix::process::{PidfdFlags, PidfdGetfdFlags, getpid, pidfd_getfd, pidfd_open};

use super::{open_browsers, options, pages};
use crate::launch;
use crate::poll;
use crate::pool::{Lease, Options, Pool, state};
use crate::session::Record;
use crate::testing::{listen, serve};

/// A button that opens a popup whose first line asks to confirm, then for a text, and shows
/// both answers in the opener.
const OPENER: &str = "<p id=out></p><button onclick=pop()>pop</button><script>function pop() \
    { const popup = open(); popup.document.write(\"<script>opener.out.textContent = \
    confirm('sure?') + '|' + prompt('type')</\" + \"script>\"); popup.document.close() }</script>";

/// The socket inode of each connection this machine has open to `port` on 127.0.0.1.
fn connections(port: u16) -> Vec<String> {
    let table = fs::read_to_string("/proc/net/tcp").unwrap();
    let peer = format!("0100007F:{port:04X}");
    let open = |line: &str| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let open = fields.get(2) == Some(&peer.as_str()) && fields.get(3) == Some(&"01");
        open.then(|| fields.get(9).map(|inode| (*inode).to_owned()))?
    };
    table.lines().filter_map(open).collect()
}

/// The DevTools port of the lease's browser.
fn port(pool: &Pool, lease: &Lease<'_>) -> u16 {
    let session = state::session(lease.slot.browser);
    let record = pool.shared.store.load(&session).unwrap().unwrap();
    record
        .ws_url
        .split([':', '/'])
        .nth(4)
        .unwrap()
        .parse()
        .unwrap()
}

/// Shuts down every connection this process has open to `port` on 127.0.0.1.
fn sever(port: u16) {
    let open = connections(port);
    let this = pidfd_open(getpid(), PidfdFlags::empty()).unwrap();
    for entry in fs::read_dir("/proc/self/fd").unwrap().flatten() {
        let target = fs::read_link(entry.path()).unwrap_or_default();
        let inode =
            (target.to_str()).and_then(|target| target.strip_prefix("socket:[")?.strip_suffix(']'));
        let fd = entry.file_name().to_str().and_then(|fd| fd.parse().ok());
        if let (Some(inode), Some(fd)) = (inode, fd)
            && open.iter().any(|kept| kept == inode)
        {
            let socket = pidfd_getfd(&this, fd, PidfdGetfdFlags::empty()).unwrap();
            shutdown(&socket, Shutdown::Both).unwrap();
        }
    }
}

#[test]
fn jobs_sharing_a_browser_share_one_watch_that_answers_each_jobs_popups_by_its_own_plan() {
    let site = format!("http://127.0.0.1:{}/", serve(|_, _| OPENER.to_owned()));
    let pool = Pool::new(Options {
        contexts: 4,
        ..options()
    })
    .unwrap();
    let leases: Vec<_> = (0..4)
        .map(|n| pool.lease(&format!("job{n}")).unwrap())
        .collect();
    for (n, lease) in leases.iter().enumerate() {
        lease.run(["open", &site]).unwrap();
        if n == 0 {
            lease.run(["dialog", "accept"]).unwrap();
            lease.run(["dialog", "accept", "DELETE"]).unwrap();
        }
        let clicked = lease.run(["click", "button"]).unwrap();
        let dialogs = &clicked.json["dialogs"];
        assert_eq!(dialogs[0]["message"], "sure?", "{}", clicked.text);
        let answers = lease.run(["get", "text", "#out"]).unwrap().text;
        let planned = if n == 0 { "true|DELETE" } else { "false|null" };
        assert_eq!(
            answers, planned,
            "only the job that planned answers, in order"
        );
    }
    let held = connections(port(&pool, &leases[0])).len();
    assert_eq!(held, leases.len() + 1, "one connection a job and one watch");
}

#[test]
fn a_browser_whose_watch_fails_takes_no_job_and_its_jobs_fail() {
    let pool = Pool::new(options()).unwrap();
    let lease = pool.lease("a").unwrap();
    sever(port(&pool, &lease));
    let jobs = &lease.held.within.as_ref().unwrap().jobs;
    let every = Duration::from_millis(10);
    let gone = poll::until(Duration::from_secs(10), every, || {
        (!jobs.runs()).then_some(())
    });
    assert!(gone.is_some(), "the watch ends with its connection");
    let session = state::session(lease.slot.browser);
    let pid = pool.shared.store.load(&session).unwrap().unwrap().pid;
    let pid = Pid::from_raw(pid).unwrap();
    let killed = poll::until(Duration::from_secs(10), every, || {
        (!launch::alive(pid)).then_some(())
    });
    assert!(
        killed.is_some(),
        "its Chromium stops while its job still runs"
    );
    let kept = pool.shared.store.load(&session).unwrap();
    assert!(kept.is_some(), "its files stay until its last job ends");
    let failed = lease.run(["get", "url"]).err();
    assert_eq!(
        failed.map(|failed| failed.code()),
        Some("stophium.connection")
    );
    let other = pool.lease("b").unwrap();
    assert_ne!(other.slot.browser, lease.slot.browser);
    drop(lease);
    open_browsers(&pool, 1);
    assert_eq!(pool.shared.store.load(&session).unwrap(), None);
}

#[test]
fn a_persona_one_identity_retires_is_retired_for_every_identity_that_shows_it() {
    let site = format!("http://127.0.0.1:{}", serve(pages));
    let pool = Pool::new(Options {
        contexts: 2,
        max_errors: 1.0,
        ..options()
    })
    .unwrap();
    let (a, b) = (pool.lease("a").unwrap(), pool.lease("b").unwrap());
    let shared = a.slot.persona.clone();
    assert!(b.slot.persona == shared, "a new identity joins a browser");
    drop(b);
    a.run(["open", &format!("{site}/blocked")]).unwrap();
    let full = pool.lease("c").unwrap();
    thread::scope(|scope| {
        let starting = scope.spawn(|| pool.lease("b").unwrap().slot.persona.clone());
        let every = Duration::from_millis(5);
        let launching = poll::until(Duration::from_secs(30), every, || {
            pool.shared.state().launching.is_some().then_some(())
        });
        assert!(launching.is_some(), "b starts a browser with its persona");
        drop(a);
        let started = starting.join().unwrap();
        assert!(
            started != shared,
            "b's new browser shows the persona a retired"
        );
    });
    drop(full);
}

#[test]
fn a_browser_that_stops_answering_frees_its_job_in_time_and_is_killed_reaped_and_removed() {
    let pool = Pool::new(Options {
        open_timeout: Duration::from_secs(5),
        idle: Duration::from_secs(1),
        ..options()
    })
    .unwrap();
    let lease = pool.lease("a").unwrap();
    let session = state::session(lease.slot.browser);
    let pid = pool.shared.store.load(&session).unwrap().unwrap().pid;
    let pid = Pid::from_raw(pid).unwrap();
    kill_process_group(pid, Signal::STOP).unwrap();
    let stuck = thread::scope(|scope| {
        let (dropped, done) = mpsc::channel();
        let watchdog = scope.spawn(move || {
            let stuck = done.recv_timeout(Duration::from_secs(30)).is_err();
            stuck && kill_process_group(pid, Signal::KILL).is_ok()
        });
        drop(lease);
        dropped.send(()).ok();
        watchdog.join().unwrap()
    });
    assert!(
        !stuck,
        "dropping the job waited for a browser that stopped answering"
    );
    open_browsers(&pool, 0);
    let reaped = waitpid(Some(pid), WaitOptions::NOHANG);
    assert_eq!(reaped.err(), Some(Errno::CHILD));
    let left = fs::read_dir(pool.shared.dir.join("sessions")).map(Iterator::count);
    assert_eq!(left.unwrap_or(0), 0, "the browser's files are gone");
}

/// Relays `client` to the DevTools port of the browser `pid`, and the browser's bytes back one
/// every 200 ms, each well within any read's timeout, until the browser is gone.
fn drip(client: &TcpStream, port: u16, pid: Pid) {
    let browser = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (mut up, mut down) = (browser.try_clone().unwrap(), client.try_clone().unwrap());
    thread::spawn(move || io::copy(&mut down, &mut up));
    let (mut from, mut to) = (browser, client);
    let mut byte = [0];
    while launch::alive(pid) && from.read_exact(&mut byte).is_ok() && to.write_all(&byte).is_ok() {
        thread::sleep(Duration::from_millis(200));
    }
    client.shutdown(std::net::Shutdown::Both).ok();
}

#[test]
fn a_job_whose_end_runs_late_kills_its_browser_which_ends_the_wait() {
    let pool = Pool::new(Options {
        open_timeout: Duration::from_secs(2),
        ..options()
    })
    .unwrap();
    let lease = pool.lease("a").unwrap();
    let session = state::session(lease.slot.browser);
    let record = pool.shared.store.load(&session).unwrap().unwrap();
    let (chromium, pid) = (port(&pool, &lease), Pid::from_raw(record.pid).unwrap());
    let slow = listen(move |client| drip(&client, chromium, pid));
    let ws_url = (record.ws_url).replacen(&format!("127.0.0.1:{chromium}"), &slow.to_string(), 1);
    let dripping = Record { ws_url, ..record };
    pool.shared.store.save(&session, &dripping).unwrap();
    let started = Instant::now();
    drop(lease);
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "the job's end took {:?}",
        started.elapsed()
    );
    let every = Duration::from_millis(10);
    let killed = poll::until(Duration::from_secs(5), every, || {
        (!launch::alive(pid)).then_some(())
    });
    assert!(killed.is_some(), "the browser it ran late in was killed");
    open_browsers(&pool, 0);
}
