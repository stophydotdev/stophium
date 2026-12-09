//! A watch: a thread with a DevTools connection of its own, attached to every tab of one
//! browser, that hands what Chromium sends to a [`Handler`] until it is stopped or the browser
//! goes away. The dialog guard and the network recorder are watches. A plain command runs its
//! watches beside it; a long-lived `batch` or `mcp` keeps them in [`Kept`] for all its commands.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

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
        let session = text("/sessionId")?.to_owned();
        let id = text("/targetInfo/targetId")?.to_owned();
        Some(Self { session, id })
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
        let worker = thread::spawn(move || {
            let watching = Watching::attach(&url, handler);
            ready.send(watching.is_ok()).ok();
            watching.map(|mut watching| watching.watch(&stopping)).ok();
        });
        if attached.recv_timeout(READY_WAIT) != Ok(true) {
            stop.store(true, Ordering::SeqCst);
            return None;
        }
        let ws_url = ws_url.to_owned();
        Some(Self {
            ws_url,
            shared,
            stop,
            worker,
        })
    }

    pub(crate) fn shared(&self) -> &S {
        &self.shared
    }

    /// Whether it still watches: it ends once the browser has gone.
    pub(crate) fn running(&self) -> bool {
        !self.worker.is_finished()
    }

    /// Stops the watch once it has handled what Chromium sent, and returns what it shared.
    pub(crate) fn stop(self) -> Arc<S> {
        self.stop.store(true, Ordering::SeqCst);
        self.worker.join().ok();
        self.shared
    }
}

/// The watch's own thread: its connection and its handler.
struct Watching<H> {
    connection: Connection,
    handler: H,
}

impl<H: Handler> Watching<H> {
    /// Attaches to every tab now open and to each that opens later. Chromium reports the open
    /// ones before it answers `Target.setAutoAttach`.
    fn attach(ws_url: &str, handler: H) -> Result<Self> {
        let connection = Connection::open(ws_url)?;
        let mut watching = Self {
            connection,
            handler,
        };
        let pages = json!({"autoAttach": true, "waitForDebuggerOnStart": H::HOLD,
            "flatten": true, "filter": [{"type": "page"}]});
        watching
            .connection
            .call("Target.setAutoAttach", pages, None)?;
        while let Ok(event) = watching
            .connection
            .wait_for(attached, Duration::ZERO, "tabs")
        {
            watching.handle(&event, true);
        }
        watching.handler.ready(&mut watching.connection);
        Ok(watching)
    }

    /// Handles each event until `stop` is set, then releases the tabs; returns at once when
    /// the browser goes away.
    fn watch(&mut self, stop: &AtomicBool) {
        while !stop.load(Ordering::SeqCst) {
            match self.connection.wait_for(|_| true, POLL, "events") {
                Ok(event) => self.handle(&event, false),
                Err(failure) if failure.code == Code::Timeout => (),
                Err(_) => return,
            }
        }
        self.release();
    }

    /// Hands the event to the handler; `open` for a tab open when the watch started.
    fn handle(&mut self, event: &Event, open: bool) {
        match Tab::of(event).filter(|_| attached(event)) {
            Some(tab) => self.handler.attach(&mut self.connection, &tab, open),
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
            self.handle(&event, false);
        }
        let off = json!({"autoAttach": false, "waitForDebuggerOnStart": false, "flatten": true});
        let released = H::HOLD
            && self
                .connection
                .call("Target.setAutoAttach", off, None)
                .is_ok();
        while released && let Ok(event) = self.connection.wait_for(attached, Duration::ZERO, "tabs")
        {
            let held = field(&event.params, "/targetInfo/targetId", ATTACHED);
            held.and_then(|id| attach(&mut self.connection, &id))
                .and_then(|session| self.connection.call(RUN, json!({}), Some(&session)))
                .ok();
        }
    }
}

fn attached(event: &Event) -> bool {
    event.method == ATTACHED
}

/// A new session on the tab `id`, outside auto-attach.
pub(crate) fn attach(connection: &mut Connection, id: &str) -> Result<String> {
    let target = json!({"targetId": id, "flatten": true});
    let attached = connection.call("Target.attachToTarget", target, None)?;
    field(&attached, "/sessionId", "Target.attachToTarget")
}

/// The watch a long-lived `batch` or `mcp` keeps for all its commands, stopped when dropped.
pub(crate) struct Kept<S>(RefCell<Option<Watch<S>>>);

impl<S> Default for Kept<S> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<S> Kept<S> {
    /// Runs `using` on the kept watch once it watches the browser at `ws_url`: one that
    /// stopped, or watches another browser, is stopped and replaced by what `start` starts.
    /// `None` when that could not attach.
    pub(crate) fn on<T>(
        &self,
        ws_url: &str,
        start: impl FnOnce() -> Option<Watch<S>>,
        using: impl FnOnce(&Watch<S>) -> T,
    ) -> Option<T> {
        let mut kept = self.0.borrow_mut();
        let stale = |watch: &mut Watch<S>| watch.ws_url != ws_url || !watch.running();
        if let Some(stale) = kept.take_if(stale) {
            stale.stop();
        }
        if kept.is_none() {
            *kept = start();
        }
        kept.as_ref().map(using)
    }

    /// Runs `using` on the kept watch, if there is one.
    pub(crate) fn with<T>(&self, using: impl FnOnce(&Watch<S>) -> T) -> Option<T> {
        self.0.borrow().as_ref().map(using)
    }
}

impl<S> Drop for Kept<S> {
    fn drop(&mut self) {
        if let Some(watch) = self.0.get_mut().take() {
            watch.stop();
        }
    }
}
