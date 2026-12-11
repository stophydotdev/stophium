//! A watch: a thread with a DevTools connection of its own, attached to every tab of one
//! browser, that hands what Chromium sends to a [`Handler`] until it is stopped or the browser
//! goes away. The dialog guard and the network recorder are watches. A plain command runs its
//! watches beside it; a long-lived `batch` or `mcp` keeps them in [`Kept`] for all its commands.

mod handler;
mod kept;

use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::cdp::{Connection, Event, Outbox, Outcome, Watched, answered, field, text};
use crate::failure::Result;
pub(crate) use handler::{Handler, Opened, attached_to, opener};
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
    static STARTING: RefCell<Vec<Arc<Starting>>> = RefCell::default();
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
    attached: Mutex<Option<Receiver<bool>>>,
    result: OnceLock<bool>,
    since: Instant,
    stop: Arc<AtomicBool>,
}

impl Starting {
    /// Waits for the watch to attach, up to [`READY_WAIT`] from its start; one that does not
    /// is told to stop.
    fn attached(&self) -> bool {
        self.attached_within(READY_WAIT.saturating_sub(self.since.elapsed()))
    }

    /// [`Starting::attached`], waiting `left` at most.
    fn attached_within(&self, left: Duration) -> bool {
        *self.result.get_or_init(|| self.wait(left))
    }

    fn wait(&self, left: Duration) -> bool {
        let signal = self
            .attached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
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
    starting: Arc<Starting>,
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
        let worker = thread::Builder::new().spawn(move || {
            let watching = Watching::attach(&url, handler);
            ready.send(watching.is_ok()).ok();
            watching
                .map(|mut watching| watching.watch(&stopping, &woken))
                .ok();
        });
        let worker = worker.ok()?;
        let starting = Arc::new(Starting {
            attached: Mutex::new(Some(attached)),
            result: OnceLock::new(),
            since: Instant::now(),
            stop,
        });
        STARTING.with_borrow_mut(|started| started.push(Arc::clone(&starting)));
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

    /// Whether it attached to every tab within `left`; one that did not is told to stop.
    pub(crate) fn attached_within(&self, left: Duration) -> bool {
        self.starting.attached_within(left)
    }

    /// A socket that wakes the watch's thread for [`Handler::woken`] each time a byte is
    /// written to it.
    pub(crate) fn waker(&self) -> Option<UnixStream> {
        self.wake.try_clone().ok()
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

    /// Handles each event and answer, and each wake by [`Watch::waker`], until `stop` is set
    /// and `woken` wakes it, then releases the tabs; returns at once when the browser goes away.
    fn watch(&mut self, stop: &AtomicBool, woken: &UnixStream) {
        while !stop.load(Ordering::SeqCst) {
            match self.connection.next_event(woken.as_fd()) {
                Ok(Watched::Event(event)) => self.handle(&event, false),
                Ok(Watched::Answer(id, outcome)) => self.answer(id, &outcome),
                Ok(Watched::Woken) if !stop.load(Ordering::SeqCst) => self.woken(woken),
                Ok(Watched::Woken) => (),
                Err(_) => return,
            }
        }
        self.release();
    }

    /// Hands the handler the answer to a command it sent with [`Outbox::ask`].
    fn answer(&mut self, id: u64, outcome: &Outcome) {
        self.handler
            .answer(&mut self.connection, id, answered(outcome));
    }

    /// Reads what woke the watch and hands the wake to the handler.
    fn woken(&mut self, mut woken: &UnixStream) {
        if woken.read(&mut [0; 64]).is_ok_and(|read| read > 0) {
            self.handler.woken(&mut self.connection);
        }
    }

    /// Handles what Chromium sent before it answers a [`BARRIER`], the answers to what the
    /// handler asked for meanwhile, and what those led to, within [`Handler::DRAIN`]. What was
    /// read by then is handled even past it.
    fn drain(&mut self) {
        let Ok(barrier) = self.connection.ask(BARRIER, json!({}), None) else {
            return self.handle_queued();
        };
        let deadline = Instant::now() + H::DRAIN;
        while self.connection.pending()
            && let Ok(next) = self.connection.next_by(deadline)
        {
            match next {
                Some(Watched::Event(event)) => self.handle(&event, false),
                Some(Watched::Answer(id, outcome)) if id != barrier => self.answer(id, &outcome),
                Some(Watched::Answer(..) | Watched::Woken) | None => (),
            }
        }
    }

    /// Handles the events read while the handler waited for its own answers.
    fn handle_queued(&mut self) {
        while let Ok(event) = self.connection.wait_for(|_| true, Duration::ZERO, "events") {
            self.handle(&event, false);
        }
    }

    /// Hands the event to the handler; `open` for a tab open when the watch started.
    fn handle(&mut self, event: &Event, open: bool) {
        let Some(tab) = attached_to(event).filter(|_| attached(event)) else {
            return self.handler.event(&mut self.connection, event);
        };
        let context = text(&event.params, "/targetInfo/browserContextId").map(str::to_owned);
        let opened = Opened {
            tab,
            context,
            opener: opener(event).map(str::to_owned),
            open,
        };
        self.handler.attach(&mut self.connection, &opened);
    }

    /// Handles what Chromium sent: with a [`Handler::DRAIN`], what was on its way when the
    /// watch stopped too, read for that long at most. Then stops holding new tabs. Turning
    /// auto-attach off detaches every session it made, so each tab held since the last event
    /// is let run through a session of its own.
    fn release(&mut self) {
        if H::DRAIN.is_zero() {
            self.handle_queued();
        } else {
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
