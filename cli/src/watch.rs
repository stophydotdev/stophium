//! A watch: a thread with a DevTools connection of its own, attached to every tab of one
//! browser, that hands what Chromium sends to a [`Handler`] until it is stopped or the browser
//! goes away. The dialog guard and the network recorder are watches. A plain command runs its
//! watches beside it; a long-lived `batch` or `mcp` keeps them in [`Kept`] for all its commands.

mod kept;

use std::iter;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub(crate) use kept::Kept;

use crate::cdp::{Connection, Event};
use crate::failure::{Code, Result};
use crate::tab::field;

/// How long a command waits for a watch to attach to every tab.
const READY_WAIT: Duration = Duration::from_secs(10);
/// How long a read waits for an event before the watch looks at whether it should stop.
const POLL: Duration = Duration::from_millis(1);

const ATTACHED: &str = "Target.attachedToTarget";
/// Lets a tab that Chromium holds at its start run.
pub(crate) const RUN: &str = "Runtime.runIfWaitingForDebugger";

/// What a watch does in each tab and with each event.
pub(crate) trait Handler: Send + 'static {
    /// Whether Chromium holds each new tab at its start until [`Handler::attach`] sends
    /// [`RUN`] to it, so the tab does nothing the handler misses.
    const HOLD: bool = false;
    /// How long a stopping watch goes on reading what Chromium sends. It handles what it
    /// already read in any case.
    const DRAIN: Duration = Duration::ZERO;

    /// Turns on what the handler needs in a tab Chromium just attached the watch to: `open`
    /// for one that was open when the watch started.
    fn attach(&mut self, connection: &mut Connection, tab: &Tab, open: bool);

    /// Runs once every tab open at the start is attached, before the watch says it is ready.
    fn ready(&mut self, _connection: &mut Connection) {}

    /// Handles any event but an attach.
    fn event(&mut self, connection: &mut Connection, event: &Event);
}

/// A tab Chromium attached a watch to: the watch's session on it, and the tab's id.
#[derive(Clone)]
pub(crate) struct Tab {
    pub(crate) session: String,
    pub(crate) id: String,
}

impl Tab {
    fn of(event: &Event) -> Option<Self> {
        let text = |pointer| event.params.pointer(pointer).and_then(Value::as_str);
        Some(Self {
            session: text("/sessionId")?.to_owned(),
            id: text("/targetInfo/targetId")?.to_owned(),
        })
    }
}

/// A running watch, and `S`: what its handler shares with the commands.
pub(crate) struct Watch<S> {
    ws_url: String,
    shared: Arc<S>,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

impl<S> Watch<S> {
    /// Runs `handler` on the browser at `ws_url`, sharing `shared` with it; `None` when it
    /// could not attach to every tab in time.
    pub(crate) fn start(ws_url: &str, shared: Arc<S>, handler: impl Handler) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, attached) = mpsc::channel();
        let (url, stopping) = (ws_url.to_owned(), Arc::clone(&stop));
        let worker = thread::spawn(move || run(&url, handler, &stopping, &ready));
        if attached.recv_timeout(READY_WAIT) == Ok(true) {
            let ws_url = ws_url.to_owned();
            return Some(Self {
                ws_url,
                shared,
                stop,
                worker,
            });
        }
        stop.store(true, Ordering::SeqCst);
        None
    }

    pub(crate) fn shared(&self) -> &S {
        &self.shared
    }

    /// Whether it still watches: it ends once the browser has gone.
    pub(crate) fn running(&self) -> bool {
        !self.worker.is_finished()
    }

    fn watches(&self, ws_url: &str) -> bool {
        self.ws_url == ws_url && self.running()
    }

    /// Stops the watch once it has handled what Chromium sent, and returns what it shared.
    pub(crate) fn stop(self) -> Arc<S> {
        self.stop.store(true, Ordering::SeqCst);
        self.worker.join().ok();
        self.shared
    }
}

/// Attaches to every tab, says on `ready` whether it could, then watches until `stop` is set.
fn run(ws_url: &str, handler: impl Handler, stop: &AtomicBool, ready: &Sender<bool>) {
    let Ok(mut thread) = Thread::attach(ws_url, handler) else {
        ready.send(false).ok();
        return;
    };
    ready.send(true).ok();
    thread.watch(stop);
}

/// The watch's own thread: its connection and its handler.
struct Thread<H> {
    connection: Connection,
    handler: H,
}

impl<H: Handler> Thread<H> {
    /// Attaches to every tab now open and to each that opens later. Chromium reports the open
    /// ones before it answers `Target.setAutoAttach`.
    fn attach(ws_url: &str, handler: H) -> Result<Self> {
        let mut connection = Connection::open(ws_url)?;
        let pages = json!({"autoAttach": true, "waitForDebuggerOnStart": H::HOLD,
            "flatten": true, "filter": [{"type": "page"}]});
        connection.call("Target.setAutoAttach", pages, None)?;
        let mut thread = Self {
            connection,
            handler,
        };
        let attached = |event: &Event| event.method == ATTACHED;
        let reported = || {
            thread
                .connection
                .wait_for(attached, Duration::ZERO, "tabs")
                .ok()
        };
        let open: Vec<Tab> = iter::from_fn(reported)
            .filter_map(|event| Tab::of(&event))
            .collect();
        for tab in &open {
            thread.handler.attach(&mut thread.connection, tab, true);
        }
        thread.handler.ready(&mut thread.connection);
        Ok(thread)
    }

    /// Handles each event until `stop` is set, then releases the tabs; returns at once when
    /// the browser goes away.
    fn watch(&mut self, stop: &AtomicBool) {
        while !stop.load(Ordering::SeqCst) {
            match self.connection.wait_for(|_| true, POLL, "events") {
                Ok(event) => self.handle(&event),
                Err(failure) if failure.code == Code::Timeout => (),
                Err(_) => return,
            }
        }
        self.release();
    }

    fn handle(&mut self, event: &Event) {
        match Tab::of(event).filter(|_| event.method == ATTACHED) {
            Some(tab) => self.handler.attach(&mut self.connection, &tab, false),
            None => self.handler.event(&mut self.connection, event),
        }
    }

    /// Handles what Chromium sent, reading on for [`Handler::DRAIN`], then stops holding new
    /// tabs. Turning auto-attach off detaches every session it made, so each tab held since
    /// the last event is let run through a session of its own.
    fn release(&mut self) {
        let drained = Instant::now() + H::DRAIN;
        let wait = || POLL.min(drained.saturating_duration_since(Instant::now()));
        while let Ok(event) = self.connection.wait_for(|_| true, wait(), "events") {
            self.handle(&event);
        }
        if !H::HOLD {
            return;
        }
        let off = json!({"autoAttach": false, "waitForDebuggerOnStart": false, "flatten": true});
        if self
            .connection
            .call("Target.setAutoAttach", off, None)
            .is_err()
        {
            return;
        }
        let attached = |event: &Event| event.method == ATTACHED;
        while let Ok(event) = self.connection.wait_for(attached, Duration::ZERO, "tabs") {
            let held = field(&event.params, "/targetInfo/targetId", ATTACHED);
            held.and_then(|id| attach(&mut self.connection, &id))
                .and_then(|session| self.connection.call(RUN, json!({}), Some(&session)))
                .ok();
        }
    }
}

/// A new session on the tab `id`, outside auto-attach.
pub(crate) fn attach(connection: &mut Connection, id: &str) -> Result<String> {
    let target = json!({"targetId": id, "flatten": true});
    let attached = connection.call("Target.attachToTarget", target, None)?;
    field(&attached, "/sessionId", "Target.attachToTarget")
}
