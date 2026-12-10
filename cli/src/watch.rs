//! A watch: a thread with a DevTools connection of its own, attached to every tab of one
//! browser, that hands what Chromium sends to a [`Handler`] until it is stopped or the browser
//! goes away. The dialog guard and the network recorder are watches. A plain command runs its
//! watches beside it; a long-lived `batch` or `mcp` keeps them in [`Kept`] for all its commands.

mod handler;
mod kept;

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
pub(crate) use handler::{Handler, attached_to, opener};
pub(crate) use kept::Kept;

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
    /// The threads of watches told to stop that nothing has waited for yet.
    static ENDING: RefCell<Vec<JoinHandle<()>>> = RefCell::default();
}

/// Waits until every watch this thread started is attached to every tab, or gave up. A
/// command calls it once it has its own connection, so the watches it runs beside attach at
/// the same time as each other and as that connection.
pub(crate) fn ready() {
    for starting in STARTING.take() {
        starting.attached();
    }
}

/// Waits until every watch [`Watch::end`] told to stop has released its tabs. A command calls it
/// before it returns, so the watches it ran beside stop at the same time as each other.
pub(crate) fn ended() {
    for worker in ENDING.take() {
        worker.join().ok();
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
    /// for it to attach: [`ready`] waits. Only tabs of the browser context `within` reach the
    /// handler, when it names one. `None` when no thread could start.
    pub(crate) fn start(
        ws_url: &str,
        within: Option<&str>,
        shared: Arc<S>,
        handler: impl Handler,
    ) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, attached) = mpsc::channel();
        let (wake, woken) = UnixStream::pair().ok()?;
        let (url, stopping) = (ws_url.to_owned(), Arc::clone(&stop));
        let within = within.map(str::to_owned);
        let worker = thread::spawn(move || {
            let watching = Watching::attach(&url, within, handler);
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
    /// watch that did not attach in time is left to end by itself. Watches told to stop before
    /// finish too.
    pub(crate) fn stop(self) -> Arc<S> {
        let shared = Arc::clone(&self.shared);
        self.end();
        ended();
        shared
    }

    /// Tells the watch to stop once it has handled what Chromium sent, without waiting: the
    /// next [`Watch::stop`] or [`ended`] waits for it. A watch that did not attach in time is
    /// left to end by itself.
    pub(crate) fn end(mut self) {
        if self.starting.attached() {
            self.starting.stop.store(true, Ordering::SeqCst);
            self.wake.write_all(&[1]).ok();
            ENDING.with_borrow_mut(|ending| ending.push(self.worker));
        }
    }
}

/// The watch's own thread: its connection, its handler, and the browser context it keeps to.
struct Watching<H> {
    connection: Connection,
    handler: H,
    within: Option<String>,
}

impl<H: Handler> Watching<H> {
    /// Attaches to every tab now open and to each that opens later. Chromium reports the open
    /// ones before it answers `Target.setAutoAttach`.
    fn attach(ws_url: &str, within: Option<String>, handler: H) -> Result<Self> {
        let connection = Connection::open(ws_url)?;
        let mut watching = Self {
            connection,
            handler,
            within,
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
        let context = text(&event.params, "/targetInfo/browserContextId");
        let outside = (self.within.as_deref()).is_some_and(|within| context != Some(within));
        let Some(tab) = attached_to(event).filter(|_| attached(event)) else {
            return self.handler.event(&mut self.connection, event);
        };
        if outside {
            return self.leave(&tab);
        }
        if let Some(opener) = opener(event) {
            self.handler.opened(&tab.id, opener);
        }
        self.handler.attach(&mut self.connection, &tab, open);
    }

    /// Lets go of a tab of another browser context: lets it run if the watch holds it at its
    /// start, then detaches from it.
    fn leave(&mut self, tab: &Attached) {
        if H::HOLD {
            self.connection
                .send(RUN, json!({}), Some(&tab.session))
                .ok();
        }
        let detach = json!({"sessionId": tab.session});
        self.connection
            .send("Target.detachFromTarget", detach, None)
            .ok();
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
