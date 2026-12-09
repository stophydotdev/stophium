//! What one command spent against its session's limits.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::memory::Watch;
use super::{Limits, Size, Time};
use crate::cdp::Event;
use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::session::Record;

/// How long a wait on the browser may block before it checks the time and memory limits again.
pub(crate) const TICK: Duration = Duration::from_millis(50);

/// One command's spending. Every connection the command opens shares it.
pub(crate) struct Budget {
    /// When the command first reached the browser.
    started: OnceCell<Instant>,
    limits: Cell<Limits>,
    /// Bytes received for each request, by request id.
    received: RefCell<HashMap<String, u64>>,
    refused: Cell<bool>,
    watch: RefCell<Option<Watch>>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            started: OnceCell::new(),
            limits: Cell::default(),
            received: RefCell::default(),
            refused: Cell::new(false),
            watch: RefCell::default(),
        }
    }
}

impl Budget {
    /// Applies the session's limits from now until the command ends, the time limit counting
    /// from the first call. Starting a browser takes no time from it.
    pub(crate) fn begin(&self, record: &Record) {
        self.started.get_or_init(Instant::now);
        self.limits.set(record.limits);
        if let Some(cap) = record.limits.memory {
            let mut watch = self.watch.borrow_mut();
            watch.get_or_insert_with(|| Watch::start(record.pid, cap));
        }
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
        match self.limits.get().time {
            Some(time)
                if self
                    .started
                    .get()
                    .is_some_and(|started| started.elapsed() >= time) =>
            {
                Err(Failure::maybe_ran(
                    Code::Timeout,
                    format!(
                        "{what}: the command ran out of `--limit time={}`",
                        Time(time)
                    ),
                ))
            }
            Some(_) | None => Ok(()),
        }
    }

    fn check_memory(&self, what: &str) -> Result<()> {
        let killed = self.watch.borrow().as_ref().and_then(Watch::killed);
        let (Some(killed), Some(cap)) = (killed, self.limits.get().memory) else {
            return Ok(());
        };
        Err(Failure::maybe_ran(
            Code::Limit,
            format!(
                "{what}: a renderer held {} of memory, past `--limit memory={}`, so stophium killed it (pid {}) and its tabs crashed",
                Size(killed.resident),
                Size(cap),
                killed.pid
            ),
        ))
    }

    /// Sleeps for `duration`, or fails as [`Budget::check`] does once a limit runs out.
    pub(crate) fn sleep(&self, duration: Duration) -> Result<()> {
        let until = Instant::now() + duration;
        self.check("wait")?;
        while let Some(left) = until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
        {
            thread::sleep(self.tick().map_or(left, |tick| tick.min(left)));
            self.check("wait")?;
        }
        Ok(())
    }

    /// Counts a network event's bytes. True for the event that first takes the total past the
    /// cap. `Network.dataReceived` gives each chunk as it arrives, by its size on the wire
    /// when Chromium knows it and else decoded; `Network.loadingFinished` gives the request's
    /// size on the wire with its headers, which replaces its chunks. Chromium hands a script's
    /// body to a background parser, so a script counts only once it has finished.
    pub(crate) fn count(&self, event: &Event) -> bool {
        let (Some(cap), Some(id)) = (
            self.bytes(),
            event.params.get("requestId").and_then(Value::as_str),
        ) else {
            return false;
        };
        let finished = event.method == "Network.loadingFinished";
        if !finished && event.method != "Network.dataReceived" {
            return false;
        }
        let length = |name| event.params.get(name).and_then(Value::as_u64).unwrap_or(0);
        let wire = length("encodedDataLength");
        let mut received = self.received.borrow_mut();
        let entry = received.entry(id.to_owned()).or_default();
        *entry = if finished {
            wire
        } else {
            *entry + wire.max(length("dataLength"))
        };
        let first = received.values().sum::<u64>() > cap && !self.refused.get();
        self.refused.set(self.refused.get() || first);
        first
    }

    /// The command's result once its limits are counted: a renderer it killed turns any result
    /// into that failure, and refused requests are said in the output or the failure. The
    /// memory watch stops first, so it cannot kill a renderer after this reports.
    pub(crate) fn finish(&self, outcome: Result<Output>) -> Result<Output> {
        if let Some(watch) = self.watch.borrow_mut().as_mut() {
            watch.stop();
        }
        let reported = matches!(&outcome, Err(failure) if failure.code == Code::Limit);
        if !reported {
            self.check_memory("the command")?;
        }
        if !self.refused.get() {
            return outcome;
        }
        let received: u64 = self.received.borrow().values().sum();
        let cap = self.bytes().unwrap_or_default();
        let note = format!(
            "limit bytes reached: the tab received {} of `--limit bytes={}`, so stophium refused its later requests and stopped its loads",
            Size(received),
            Size(cap)
        );
        let mut output = outcome.map_err(|failure| Failure {
            message: format!("{}; {note}", failure.message),
            ..failure
        })?;
        output.text.push('\n');
        output.text.push_str(&note);
        if let Some(fields) = output.json.as_object_mut() {
            let limit = json!({"reached": "bytes", "received": received});
            fields.insert("limit".to_owned(), limit);
        }
        Ok(output)
    }
}
