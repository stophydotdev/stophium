//! What one command spent against its session's limits.
//!
//! `--limit memory` runs a thread beside the command that reads the memory of each renderer of
//! the session's browser and kills one that holds more than the cap. Pages see no switch and no
//! DevTools call. `--js-flags=--max-old-space-size` would bound only the JavaScript heap, and
//! pages read that bound back as `performance.memory.jsHeapSizeLimit`.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};

use super::{Limits, SIZES, TIMES, written};
use crate::cdp::Event;
use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::poll;
use crate::session::Record;

/// How long a wait on the browser may block before it checks the time and memory limits again.
const TICK: Duration = Duration::from_millis(50);
/// How often the memory watch reads the renderers' memory. A page that allocates 1 GB a second
/// passes the cap by at most a tenth of that before it is stopped.
const MEMORY_POLL: Duration = Duration::from_millis(100);
/// How long the memory watch waits for a renderer it killed to let go of its memory, so the
/// next command's watch does not find it still holding that and kill it again.
const KILL_WAIT: Duration = Duration::from_secs(5);
/// How a renderer's command line names it. The zygote forks renderers and rewrites their
/// command line into one string, so the switch is not an argument of its own.
const RENDERER: &[u8] = b"--type=renderer";

/// One command's spending. Every connection the command opens shares it.
#[derive(Default)]
pub(crate) struct Budget {
    /// When the command first reached the browser.
    started: OnceCell<Instant>,
    limits: Cell<Limits>,
    /// Bytes received for each request, by request id.
    received: RefCell<HashMap<String, u64>>,
    refused: Cell<bool>,
    /// The running memory watch: dropping the sender stops it at once.
    watch: RefCell<Option<(Sender<()>, JoinHandle<()>)>>,
    /// The pid and memory of the first renderer the memory watch killed.
    killed: Arc<OnceLock<(i32, u64)>>,
}

impl Budget {
    /// Applies the session's limits from now until the command ends, the time limit counting
    /// from the first call. Starting a browser takes no time from it.
    pub(crate) fn begin(&self, record: &Record) {
        self.started.get_or_init(Instant::now);
        self.limits.set(record.limits);
        let Some(cap) = record.limits.memory else {
            return;
        };
        let (group, killed) = (record.pid, Arc::clone(&self.killed));
        self.watch.borrow_mut().get_or_insert_with(|| {
            let (stop, stopped) = mpsc::channel();
            let thread = thread::spawn(move || watch(group, cap, &stopped, &killed));
            (stop, thread)
        });
    }

    /// The byte cap, when the command's connections must count what the network delivers.
    pub(crate) fn bytes(&self) -> Option<u64> {
        self.limits.get().bytes
    }

    /// How long a wait may block between checks, or `None` with no time or memory limit.
    pub(crate) fn tick(&self) -> Option<Duration> {
        let limits = self.limits.get();
        (limits.time.is_some() || limits.memory.is_some()).then_some(TICK)
    }

    /// Fails once the command has run out of time, or a renderer passed the memory limit.
    pub(crate) fn check(&self, what: &str) -> Result<()> {
        self.check_memory(what)?;
        match (self.limits.get().time, self.started.get()) {
            (Some(time), Some(started)) if started.elapsed() >= time => {
                let time = written(u64::try_from(time.as_millis()).unwrap_or(u64::MAX), &TIMES);
                let message = format!("{what}: the command ran out of `--limit time={time}`");
                Err(Failure::maybe_ran(Code::Timeout, message))
            }
            _ => Ok(()),
        }
    }

    fn check_memory(&self, what: &str) -> Result<()> {
        let (Some((pid, held)), Some(cap)) = (self.killed.get(), self.limits.get().memory) else {
            return Ok(());
        };
        let (held, cap) = (written(*held, &SIZES), written(cap, &SIZES));
        let message = format!(
            "{what}: a renderer held {held} of memory, past `--limit memory={cap}`, so stophium killed it (pid {pid}) and its tabs crashed"
        );
        Err(Failure::maybe_ran(Code::Limit, message))
    }

    /// Sleeps for `duration`, or fails as [`Budget::check`] does once a limit runs out.
    pub(crate) fn sleep(&self, duration: Duration) -> Result<()> {
        let every = self.tick().unwrap_or(duration);
        poll::until(duration, every, || self.check("wait").err()).map_or(Ok(()), Err)
    }

    /// Counts a network event's bytes. True for the event that first takes the total past the
    /// cap. `Network.dataReceived` gives each chunk as it arrives, by its size on the wire
    /// when Chromium knows it and else decoded; `Network.loadingFinished` gives the request's
    /// size on the wire with its headers, which replaces its chunks. Chromium hands a script's
    /// body to a background parser, so a script counts only once it has finished.
    pub(crate) fn count(&self, event: &Event) -> bool {
        let finished = event.method == "Network.loadingFinished";
        let counted = finished || event.method == "Network.dataReceived";
        let id = event.params.get("requestId").and_then(Value::as_str);
        let (Some(cap), Some(id)) = (self.bytes(), id.filter(|_| counted)) else {
            return false;
        };
        let length = |name| event.params.get(name).and_then(Value::as_u64).unwrap_or(0);
        let (wire, chunk) = (length("encodedDataLength"), length("dataLength"));
        let mut received = self.received.borrow_mut();
        let entry = received.entry(id.to_owned()).or_default();
        *entry = if finished {
            wire
        } else {
            *entry + wire.max(chunk)
        };
        received.values().sum::<u64>() > cap && !self.refused.replace(true)
    }

    /// The command's result once its limits are counted: a renderer it killed turns any result
    /// into that failure, and refused requests are said in the output or the failure. The
    /// memory watch stops first, so it cannot kill a renderer after this reports.
    pub(crate) fn finish(&self, outcome: Result<Output>) -> Result<Output> {
        if let Some((stop, thread)) = self.watch.take() {
            drop(stop);
            thread.join().ok();
        }
        if !matches!(&outcome, Err(failure) if failure.code == Code::Limit) {
            self.check_memory("the command")?;
        }
        if !self.refused.get() {
            return outcome;
        }
        let received: u64 = self.received.borrow().values().sum();
        let (got, cap) = (
            written(received, &SIZES),
            written(self.bytes().unwrap_or(0), &SIZES),
        );
        let note = format!(
            "limit bytes reached: the tab received {got} of `--limit bytes={cap}`, so stophium refused its later requests and stopped its loads"
        );
        let mut output = outcome.map_err(|failure| Failure {
            message: format!("{}; {note}", failure.message),
            ..failure
        })?;
        output.text = format!("{}\n{note}", output.text);
        if let Some(fields) = output.json.as_object_mut() {
            let limit = json!({"reached": "bytes", "received": received});
            fields.insert("limit".to_owned(), limit);
        }
        Ok(output)
    }
}

/// Kills each renderer of the browser `group` that holds more than `cap`, until `stopped`.
fn watch(group: i32, cap: u64, stopped: &Receiver<()>, killed: &OnceLock<(i32, u64)>) {
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(MEMORY_POLL) {
        let kill =
            |pid| Pid::from_raw(pid).is_some_and(|id| kill_process(id, Signal::KILL).is_ok());
        let over = renderers(group).filter(|(_, held)| *held > cap);
        for (pid, held) in over.filter(|(pid, _)| kill(*pid)) {
            killed.set((pid, held)).ok();
            poll::until(KILL_WAIT, TICK, || memory(pid).is_none().then_some(()));
        }
    }
}

/// Each renderer in the browser's process group, where Chromium starts every helper process,
/// and the memory it holds.
fn renderers(group: i32) -> impl Iterator<Item = (i32, u64)> {
    let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
    let pids = entries.filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok());
    let group = group.to_string();
    let renderer = move |pid: &i32| {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let mut fields = stat
            .rsplit_once(')')
            .map(|(_, fields)| fields.split_whitespace());
        fields.as_mut().and_then(|fields| fields.nth(2)) == Some(group.as_str())
            && fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|cmdline| cmdline.windows(RENDERER.len()).any(|part| part == RENDERER))
    };
    pids.filter(renderer)
        .filter_map(|pid| Some((pid, memory(pid)?)))
}

/// The memory a process holds, resident plus what the kernel swapped out of it; `None` once
/// it has exited and let go of it.
fn memory(pid: i32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kb = |field: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(field))?;
        line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()
    };
    kb("VmRSS:")?
        .checked_add(kb("VmSwap:").unwrap_or(0))?
        .checked_mul(1024)
}
