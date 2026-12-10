//! Runs jobs on a [`stophium::Pool`] against pages this program serves, on several threads at
//! once, as ten identities, then prints how long they took and the most browsers and memory
//! they held. `STOPHIUM_CHROME` names the browser:
//!
//! `cargo run --example pool -- [jobs=50] [threads=10] [contexts=5]`

use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use std::{fs, thread};

use stophium::{Options, Pool};

fn main() -> ExitCode {
    let mut args = std::env::args()
        .skip(1)
        .map(|arg| arg.parse::<usize>().ok());
    let mut arg = |default| args.next().flatten().unwrap_or(default);
    let (jobs, threads, contexts) = (arg(50), arg(10), arg(5));
    let options = Options {
        contexts,
        max_memory: None,
        max_cpu: None,
        ..Options::default()
    };
    let report = Pool::new(options)
        .map_err(|failure| failure.to_string())
        .and_then(|pool| run(&pool, jobs, threads));
    match report {
        Ok(report) => writeln!(io::stdout().lock(), "{report}")
            .map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS),
        Err(error) => {
            writeln!(io::stderr().lock(), "pool: {error}").ok();
            ExitCode::FAILURE
        }
    }
}

/// Runs `jobs` jobs on `threads` threads and describes how they went.
fn run(pool: &Pool, jobs: usize, threads: usize) -> Result<String, String> {
    let port = serve().map_err(|error| format!("serve: {error}"))?;
    let (next, done) = (AtomicUsize::new(0), AtomicBool::new(false));
    let started = Instant::now();
    let (failed, (browsers, memory)) = thread::scope(|scope| {
        let watching = scope.spawn(|| watch(pool, &done));
        let workers: Vec<_> = (0..threads)
            .map(|_| scope.spawn(|| work(pool, &next, jobs, port)))
            .collect();
        let failed: Vec<String> = workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect();
        done.store(true, Ordering::SeqCst);
        (failed, watching.join().unwrap_or_default())
    });
    let took = started.elapsed();
    let rate = f64::from(u32::try_from(jobs).unwrap_or(u32::MAX)) / took.as_secs_f64();
    let mut report = format!(
        "{jobs} jobs on {threads} threads in {took:.2?} ({rate:.1} jobs/s), {} failed\n\
         peak: {browsers} browsers, {memory} MB (PSS of this process and its children)",
        failed.len()
    );
    report.extend(failed.iter().map(|failure| format!("\n{failure}")));
    Ok(report)
}

/// Takes jobs until none are left. Job `n` runs as identity `n % 10`: it opens page `n`, which
/// sets a cookie, and reads the page back.
fn work(pool: &Pool, next: &AtomicUsize, jobs: usize, port: u16) -> Vec<String> {
    let mut failed = Vec::new();
    loop {
        let job = next.fetch_add(1, Ordering::SeqCst);
        if job >= jobs {
            return failed;
        }
        failed.extend(
            one(pool, job, port)
                .err()
                .map(|error| format!("job {job}: {error}")),
        );
    }
}

fn one(pool: &Pool, job: usize, port: u16) -> Result<(), String> {
    let lease = pool
        .lease(&format!("user{}", job % 10))
        .map_err(|f| f.to_string())?;
    let page = format!("http://127.0.0.1:{port}/{job}");
    lease.run(["open", &page]).map_err(|f| f.to_string())?;
    let read = lease
        .run(["get", "text", "#out"])
        .map_err(|f| f.to_string())?;
    let wanted = format!("{job}");
    (read.text == wanted).then_some(()).ok_or(read.text)
}

/// The most browsers open and the most memory in MB held at once, until `done`.
fn watch(pool: &Pool, done: &AtomicBool) -> (usize, u64) {
    let mut peak = (0, 0);
    while !done.load(Ordering::SeqCst) {
        peak = (peak.0.max(pool.browsers()), peak.1.max(memory()));
        thread::sleep(Duration::from_millis(100));
    }
    peak
}

/// The proportional set size in MB of this process and every process descended from it.
fn memory() -> u64 {
    let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
    let pids = entries.filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok());
    let parent = |pid: &u32| -> Option<(u32, u32)> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let ppid = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?;
        Some((*pid, ppid.parse().ok()?))
    };
    let parents: Vec<(u32, u32)> = pids.filter_map(|pid| parent(&pid)).collect();
    let mut family = vec![std::process::id()];
    let mut seen = 0;
    while let Some(&elder) = family.get(seen) {
        let children = parents.iter().filter(|(_, ppid)| *ppid == elder);
        family.extend(children.map(|(pid, _)| *pid));
        seen += 1;
    }
    let pss = |pid: &u32| -> Option<u64> {
        let rollup = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
        let line = rollup.lines().find_map(|line| line.strip_prefix("Pss:"))?;
        line.trim().strip_suffix("kB")?.trim().parse().ok()
    };
    family.iter().filter_map(pss).sum::<u64>() >> 10
}

/// Serves page `/n` as `<p id=out>n</p>`, with a cookie the page sets, on a free port.
fn serve() -> io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || answer(&stream));
        }
    });
    Ok(port)
}

fn answer(mut stream: &TcpStream) {
    let mut request = String::new();
    BufReader::new(stream).read_line(&mut request).ok();
    let path = request.split(' ').nth(1).unwrap_or("/");
    let page = format!(
        "<title>job {path}</title><p id=out>{}</p><script>document.cookie = 'seen=' + \
         (Number(document.cookie.split('seen=')[1] || 0) + 1)</script>",
        path.trim_start_matches('/')
    );
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{page}",
        page.len()
    );
    stream.write_all(reply.as_bytes()).ok();
}
