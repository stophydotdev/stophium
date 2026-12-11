//! What jobs share: a browser's watch, a persona, and a browser that stops answering.

use std::fs;
use std::thread;
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitOptions, kill_process_group, waitpid};

use super::{open_browsers, options, pages};
use crate::poll;
use crate::pool::{Options, Pool, state};
use crate::testing::serve;

/// A button that opens a popup whose first line asks to confirm, then for a text, and shows
/// both answers in the opener.
const OPENER: &str = "<p id=out></p><button onclick=pop()>pop</button><script>function pop() \
    { const popup = open(); popup.document.write(\"<script>opener.out.textContent = \
    confirm('sure?') + '|' + prompt('type')</\" + \"script>\"); popup.document.close() }</script>";

/// The connections this machine has open to `port` on 127.0.0.1.
fn connections(port: u16) -> usize {
    let table = fs::read_to_string("/proc/net/tcp").unwrap();
    let peer = format!("0100007F:{port:04X}");
    let open = |line: &&str| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        fields.get(2) == Some(&peer.as_str()) && fields.get(3) == Some(&"01")
    };
    table.lines().filter(open).count()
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
    let session = state::session(leases[0].slot.browser);
    let record = pool.shared.store.load(&session).unwrap().unwrap();
    let port = record.ws_url.split([':', '/']).nth(4).unwrap();
    let held = connections(port.parse().unwrap());
    assert_eq!(held, leases.len() + 1, "one connection a job and one watch");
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
fn a_browser_that_stops_answering_is_killed_reaped_and_its_files_removed() {
    let pool = Pool::new(Options {
        idle: Duration::from_secs(1),
        ..options()
    })
    .unwrap();
    let lease = pool.lease("a").unwrap();
    let session = state::session(lease.slot.browser);
    let pid = pool.shared.store.load(&session).unwrap().unwrap().pid;
    drop(lease);
    let pid = Pid::from_raw(pid).unwrap();
    kill_process_group(pid, Signal::STOP).unwrap();
    open_browsers(&pool, 0);
    let reaped = waitpid(Some(pid), WaitOptions::NOHANG);
    assert_eq!(reaped.err(), Some(Errno::CHILD));
    let left = fs::read_dir(pool.shared.dir.join("sessions")).map(Iterator::count);
    assert_eq!(left.unwrap_or(0), 0, "the browser's files are gone");
}
