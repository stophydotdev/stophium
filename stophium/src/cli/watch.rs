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

use crate::browser::tab::Attached;
use crate::cdp::{Connection, Event, field, text};
use crate::failure::Result;
pub(crate) use kept::Kept;

const READY_WAIT: Duration = Duration::from_secs(10);

const ATTACHED: &str = "Target.attachedToTarget";
pub(crate) const RUN: &str = "Runtime.runIfWaitingForDebugger";
/// A browser-wide command whose answer comes after every event Chromium sent before it.
const BARRIER: &str = "Browser.getVersion";

thread_local! {
    static STARTING: RefCell<Vec<Rc<Starting>>> = RefCell::default();
    static ENDING: RefCell<Vec<JoinHandle<()>>> = RefCell::default();
}

pub(crate) fn ready() {
    for starting in STARTING.take() {
        starting.attached();
    }
}

pub(crate) fn ended() {
    for worker in ENDING.take() {
        worker.join().ok();
    }
}

struct Starting {
    attached: RefCell<Option<Receiver<bool>>>,
    result: OnceCell<bool>,
    since: Instant,
    stop: Arc<AtomicBool>,
}

impl Starting {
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

pub(crate) trait Handler: Send + 'static {
    const HOLD: bool = false;
    const DRAIN: Duration = Duration::ZERO;

    fn opened(&mut self, _id: &str, _opener: &str) {}

    fn attach(&mut self, connection: &mut Connection, tab: &Attached, open: bool);

    fn ready(&mut self, _connection: &mut Connection) {}

    fn event(&mut self, connection: &mut Connection, event: &Event);

    fn stop(&mut self, _connection: &mut Connection) {}
}

pub(crate) fn attached_to(event: &Event) -> Option<Attached> {
    let session = text(&event.params, "/sessionId")?.to_owned();
    let id = text(&event.params, "/targetInfo/targetId")?.to_owned();
    Some(Attached { session, id })
}

pub(crate) fn opener(event: &Event) -> Option<&str> {
    text(&event.params, "/targetInfo/openerId")
}

pub(crate) struct Watch<S> {
    ws_url: String,
    shared: Arc<S>,
    starting: Rc<Starting>,
    wake: UnixStream,
    worker: JoinHandle<()>,
}

impl<S> Watch<S> {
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

    pub(crate) fn running(&self) -> bool {
        self.starting.result.get() != Some(&false) && !self.worker.is_finished()
    }

    pub(crate) fn stop(self) -> Arc<S> {
        let shared = Arc::clone(&self.shared);
        self.end();
        ended();
        shared
    }

    pub(crate) fn end(mut self) {
        if self.starting.attached() {
            self.starting.stop.store(true, Ordering::SeqCst);
            self.wake.write_all(&[1]).ok();
            ENDING.with_borrow_mut(|ending| ending.push(self.worker));
        }
    }
}

struct Watching<H> {
    connection: Connection,
    handler: H,
}

impl<H: Handler> Watching<H> {
    /// Chromium reports the open tabs before it answers `Target.setAutoAttach`.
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

    fn drain(&mut self) {
        let Ok(id) = self.connection.send(BARRIER, json!({}), None) else {
            return;
        };
        for event in self.connection.events_before(id, H::DRAIN) {
            self.handle(&event, false);
        }
        self.handle_queued();
    }

    fn handle_queued(&mut self) {
        while let Ok(event) = self.connection.wait_for(|_| true, Duration::ZERO, "events") {
            self.handle(&event, false);
        }
    }

    fn handle(&mut self, event: &Event, open: bool) {
        let Some(tab) = attached_to(event).filter(|_| attached(event)) else {
            return self.handler.event(&mut self.connection, event);
        };
        if let Some(opener) = opener(event) {
            self.handler.opened(&tab.id, opener);
        }
        self.handler.attach(&mut self.connection, &tab, open);
    }

    /// Turning auto-attach off detaches every session it made, so each tab held since the last
    /// event is let run through a session of its own.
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
