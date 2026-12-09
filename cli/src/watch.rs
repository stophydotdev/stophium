//! A watch: a thread with a DevTools connection of its own, attached to every tab of one
//! browser, that hands what Chromium sends to a [`Handler`] until it is stopped or the browser
//! goes away. The dialog guard and the network recorder are watches. A plain command runs its
//! watches beside it; a long-lived `batch` or `mcp` keeps them in [`Kept`] for all its commands.

use std::cell::{OnceCell, RefCell};
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::cdp::{Connection, Event, field, text};
use crate::failure::Result;
use crate::tab::Attached;

/// How long a command waits for a watch to attach to every tab.
const READY_WAIT: Duration = Duration::from_secs(10);

const ATTACHED: &str = "Target.attachedToTarget";
/// Lets a tab that Chromium holds at its start run.
pub(crate) const RUN: &str = "Runtime.runIfWaitingForDebugger";
/// A browser-wide command whose answer comes after every event Chromium sent before it.
const BARRIER: &str = "Browser.getVersion";

thread_local! {
    /// The watches this thread started that no command has waited for yet.
    static STARTING: RefCell<Vec<Rc<Starting>>> = RefCell::default();
}

/// Waits until every watch this thread started is attached to every tab, or gave up. A
/// command calls it once it has its own connection, so the watches it runs beside attach at
/// the same time as each other and as that connection.
pub(crate) fn ready() {
    for starting in STARTING.take() {
        starting.attached();
    }
}

/// Whether a watch attached to every tab in time, once something waited to know.
struct Starting {
    attached: RefCell<Option<Receiver<bool>>>,
    result: OnceCell<bool>,
    since: Instant,
    stop: Arc<AtomicBool>,
}

impl Starting {
    /// Waits for the watch to attach, up to [`READY_WAIT`] from its start; one that does not
    /// is told to stop.
    fn attached(&self) -> bool {
        *self.result.get_or_init(|| self.wait())
    }

    fn wait(&self) -> bool {
        let left = READY_WAIT.saturating_sub(self.since.elapsed());
        let signal = self.attached.borrow_mut().take();
        let attached = signal.is_some_and(|signal| signal.recv_timeout(left) == Ok(true));
        if !attached {
            self.stop.store(true, Ordering::SeqCst);
        }
        attached
    }
}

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
    fn attach(&mut self, connection: &mut Connection, tab: &Attached, open: bool);

    /// Runs once every tab open at the start is attached, before the watch says it is ready.
    fn ready(&mut self, _connection: &mut Connection) {}

    /// Handles any event but an attach.
    fn event(&mut self, connection: &mut Connection, event: &Event);

    /// Undoes, as the watch stops, what Chromium would keep after the watch's sessions go.
    fn stop(&mut self, _connection: &mut Connection) {}
}

/// The tab Chromium attached a watch to in `event`: the watch's session on it, and its id.
fn attached_to(event: &Event) -> Option<Attached> {
    let session = text(&event.params, "/sessionId")?.to_owned();
    let id = text(&event.params, "/targetInfo/targetId")?.to_owned();
    Some(Attached { session, id })
}

/// A running watch, and `S`: what its handler shares with the commands.
pub(crate) struct Watch<S> {
    ws_url: String,
    shared: Arc<S>,
    starting: Rc<Starting>,
    /// Written to once the watch should stop, which wakes its thread at once.
    wake: UnixStream,
    worker: JoinHandle<()>,
}

impl<S> Watch<S> {
    /// Starts `handler` on the browser at `ws_url`, sharing `shared` with it, without waiting
    /// for it to attach: [`ready`] waits. `None` when no thread could start.
    pub(crate) fn start(ws_url: &str, shared: Arc<S>, handler: impl Handler) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, attached) = mpsc::channel();
        let (wake, woken) = UnixStream::pair().ok()?;
        let (url, stopping) = (ws_url.to_owned(), Arc::clone(&stop));
        let worker = thread::spawn(move || {
            let watching = Watching::attach(&url, handler);
            ready.send(watching.is_ok()).ok();
            watching
                .map(|mut watching| watching.watch(&stopping, &woken))
                .ok();
        });
        let starting = Rc::new(Starting {
            attached: RefCell::new(Some(attached)),
            result: OnceCell::new(),
            since: Instant::now(),
            stop,
        });
        STARTING.with_borrow_mut(|started| started.push(Rc::clone(&starting)));
        let ws_url = ws_url.to_owned();
        Some(Self {
            ws_url,
            shared,
            starting,
            wake,
            worker,
        })
    }

    pub(crate) fn shared(&self) -> &S {
        &self.shared
    }

    /// Whether it still watches: it ends once the browser has gone, and one that did not
    /// attach in time never watched.
    pub(crate) fn running(&self) -> bool {
        self.starting.result.get() != Some(&false) && !self.worker.is_finished()
    }

    /// Stops the watch once it has handled what Chromium sent, and returns what it shared. A
    /// watch that did not attach in time is left to end by itself.
    pub(crate) fn stop(mut self) -> Arc<S> {
        if self.starting.attached() {
            self.starting.stop.store(true, Ordering::SeqCst);
            self.wake.write_all(&[1]).ok();
            self.worker.join().ok();
        }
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

    /// Handles each event until `stop` is set and `woken` wakes it, then releases the tabs;
    /// returns at once when the browser goes away.
    fn watch(&mut self, stop: &AtomicBool, woken: &UnixStream) {
        while !stop.load(Ordering::SeqCst) {
            match self.connection.next_event(woken.as_fd()) {
                Ok(Some(event)) => self.handle(&event, false),
                Ok(None) => (),
                Err(_) => return,
            }
        }
        self.release();
    }

    /// Handles what Chromium sent before it answers a [`BARRIER`], within [`Handler::DRAIN`].
    fn drain(&mut self) {
        let Ok(id) = self.connection.send(BARRIER, json!({}), None) else {
            return;
        };
        for event in self.connection.events_before(id, H::DRAIN) {
            self.handle(&event, false);
        }
        self.handle_queued();
    }

    /// Handles the events read while the handler waited for its own answers.
    fn handle_queued(&mut self) {
        while let Ok(event) = self.connection.wait_for(|_| true, Duration::ZERO, "events") {
            self.handle(&event, false);
        }
    }

    /// Hands the event to the handler; `open` for a tab open when the watch started.
    fn handle(&mut self, event: &Event, open: bool) {
        match attached_to(event).filter(|_| attached(event)) {
            Some(tab) => self.handler.attach(&mut self.connection, &tab, open),
            None => self.handler.event(&mut self.connection, event),
        }
    }

    /// Handles what Chromium sent: with a [`Handler::DRAIN`], what was on its way when the
    /// watch stopped too, read for that long at most. Then stops holding new tabs. Turning
    /// auto-attach off detaches every session it made, so each tab held since the last event
    /// is let run through a session of its own.
    fn release(&mut self) {
        self.handle_queued();
        if !H::DRAIN.is_zero() {
            self.drain();
        }
        self.handler.stop(&mut self.connection);
        let off = json!({"autoAttach": false, "waitForDebuggerOnStart": false, "flatten": true});
        let released = H::HOLD
            && self
                .connection
                .call("Target.setAutoAttach", off, None)
                .is_ok();
        while released && let Ok(event) = self.connection.wait_for(attached, Duration::ZERO, "tabs")
        {
            let held = field(&event.params, "/targetInfo/targetId", ATTACHED);
            held.and_then(|id| self.connection.attach(&id))
                .and_then(|session| self.connection.call(RUN, json!({}), Some(&session)))
                .ok();
        }
    }
}

fn attached(event: &Event) -> bool {
    event.method == ATTACHED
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

    /// Stops the kept watch, if there is one.
    pub(crate) fn stop(&self) {
        if let Some(watch) = self.0.borrow_mut().take() {
            watch.stop();
        }
    }
}

impl<S> Drop for Kept<S> {
    fn drop(&mut self) {
        self.stop();
    }
}
