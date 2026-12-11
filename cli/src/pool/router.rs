//! The one watch a pool keeps on each of its browsers. Chromium holds each new tab at its start
//! for it. It finds the job whose browser context holds the tab, turns on that job's dialog
//! guard in the tab, and its recorder once the job asked for one, and only then lets the tab
//! run. No job lets another's tab run before that tab is guarded, and each tab is seen by one
//! connection rather than one per job. The watch is the one writer of a job's recordings, and
//! removes them once the job ended and its last tab went.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::mem;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::json;

use crate::cdp::{Answered, Connection, Event, text};
use crate::dialog::{self, Dialogs};
use crate::network::{self, Recording};
use crate::watch::{Handler, Opened};

/// How long a job waits for the watch to turn its recorder on in the tabs it has open.
const RECORD_WAIT: Duration = Duration::from_secs(10);
/// How long the watch asks Chromium for the browser context of a tab the attach did not name.
const LOOKUP_WAIT: Duration = Duration::from_secs(1);

/// What a browser's jobs share with its watch.
#[derive(Default)]
pub(crate) struct Jobs {
    routes: Mutex<Routes>,
    /// Told when the watch turned recorders on, or stopped.
    changed: Condvar,
    /// Wakes the watch for [`Handler::woken`].
    pub(super) waker: OnceLock<UnixStream>,
}

#[derive(Default)]
struct Routes {
    /// Each job, by its browser context's id.
    jobs: HashMap<String, Arc<Job>>,
    /// The jobs that asked for a recorder the watch has not turned on yet.
    asked: Vec<Arc<Job>>,
    /// Whether the watch stopped, as when its browser went away.
    gone: bool,
}

/// What one job shares with its browser's watch.
pub(crate) struct Job {
    /// Its browser context's id.
    pub(super) id: String,
    /// What its guard found.
    pub(crate) dialogs: Arc<dialog::Shared>,
    /// What its recorder matches and has open.
    pub(crate) recording: Arc<Mutex<network::Shared>>,
    /// Whether the watch records its tabs.
    records: AtomicBool,
}

impl Job {
    /// Whether the watch records the job's tabs.
    pub(crate) fn records(&self) -> bool {
        self.records.load(Ordering::SeqCst)
    }
}

impl Jobs {
    fn routes(&self) -> MutexGuard<'_, Routes> {
        self.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The job of the browser context `id`, made when new: the watch may see its first tab
    /// before the job takes it.
    pub(crate) fn job(&self, id: &str) -> Arc<Job> {
        let mut routes = self.routes();
        let job = routes.jobs.entry(id.to_owned()).or_insert_with(|| {
            Arc::new(Job {
                id: id.to_owned(),
                dialogs: Arc::default(),
                recording: Arc::default(),
                records: AtomicBool::new(false),
            })
        });
        Arc::clone(job)
    }

    /// Forgets the job of the browser context `id`, which ended, and wakes the watch to drop
    /// the context once its last tab went.
    pub(crate) fn forget(&self, id: &str) {
        self.routes().jobs.remove(id);
        self.wake();
    }

    fn wake(&self) {
        if let Some(mut waker) = self.waker.get() {
            waker.write_all(&[1]).ok();
        }
    }

    /// Matches `patterns` in the job's recorder too, once the watch records every tab of the
    /// job, waiting [`RECORD_WAIT`] at most for it to start.
    pub(crate) fn record(&self, job: &Arc<Job>, patterns: &[String]) {
        network::add(&job.recording, patterns);
        if job.records() {
            return;
        }
        let mut routes = self.routes();
        routes.asked.push(Arc::clone(job));
        self.wake();
        let waiting = |now: &mut Routes| !job.records() && !now.gone;
        drop(
            self.changed
                .wait_timeout_while(routes, RECORD_WAIT, waiting),
        );
    }

    /// Whether the watch still runs.
    pub(crate) fn runs(&self) -> bool {
        !self.routes().gone
    }
}

/// The watch's side: each browser context's guard, recorder and tabs.
pub(super) struct Router {
    jobs: Arc<Jobs>,
    /// The folder each job's recorder writes in, named for its browser context's id.
    folder: PathBuf,
    contexts: HashMap<String, Route>,
    /// The browser context of each of the watch's sessions.
    sessions: HashMap<String, String>,
}

/// One browser context, on the watch's side.
struct Route {
    job: Arc<Job>,
    dialogs: Dialogs,
    recording: Option<Recording>,
    tabs: Vec<Opened>,
}

impl Router {
    pub(super) fn new(jobs: Arc<Jobs>, folder: PathBuf) -> Self {
        Self {
            jobs,
            folder,
            contexts: HashMap::new(),
            sessions: HashMap::new(),
        }
    }

    /// Turns the job's recorder on in every tab it has open.
    fn arm_recorder(&mut self, connection: &mut Connection, job: &Job) {
        if let Some(route) = self.contexts.get_mut(&job.id) {
            let tabs = route.tabs.clone();
            route.record(connection, &self.folder, &tabs);
        }
        job.records.store(true, Ordering::SeqCst);
    }

    /// Forgets each browser context whose job ended and whose last tab went, and removes what
    /// its recorder wrote: nothing writes there after.
    fn prune(&mut self) {
        let routes = self.jobs.routes();
        let ended = (self.contexts)
            .extract_if(|id, route| route.tabs.is_empty() && !routes.jobs.contains_key(id));
        let ended: Vec<String> = ended.map(|(id, _)| id).collect();
        drop(routes);
        for id in ended {
            fs::remove_dir_all(self.folder.join(id)).ok();
        }
    }
}

impl Route {
    /// Turns the job's recorder on in `tabs`, starting it first when new.
    fn record(&mut self, connection: &mut Connection, folder: &Path, tabs: &[Opened]) {
        let (job, recording) = (&self.job, &mut self.recording);
        let recording = recording.get_or_insert_with(|| {
            Recording::new(folder.join(&job.id), Arc::clone(&job.recording))
        });
        for opened in tabs {
            recording.attach(connection, opened);
        }
    }
}

impl Handler for Router {
    const HOLD: bool = true;

    /// Finds the tab's browser context, asking Chromium for [`LOOKUP_WAIT`] at most when the
    /// attach did not say. Turns on the guard of that context's job, and its recorder once it
    /// asked, then lets the tab run. A tab whose context stays unknown has no guard to run
    /// under, so it is closed without running.
    fn attach(&mut self, connection: &mut Connection, opened: &Opened) {
        let target = json!({"targetId": opened.tab.id});
        let id = opened.context.clone().or_else(|| {
            let asked = connection.send("Target.getTargetInfo", target.clone(), None);
            let info = connection.reply(asked.ok()?, "Target.getTargetInfo", LOOKUP_WAIT);
            text(&info.ok()?, "/targetInfo/browserContextId").map(str::to_owned)
        });
        let Some(id) = id else {
            connection.send("Target.closeTarget", target, None).ok();
            return;
        };
        let route = self.contexts.entry(id.clone()).or_insert_with(|| {
            let job = self.jobs.job(&id);
            let dialogs = Dialogs::sharing(Arc::clone(&job.dialogs));
            let (recording, tabs) = (None, Vec::new());
            Route {
                job,
                dialogs,
                recording,
                tabs,
            }
        });
        if route.job.records() {
            route.record(connection, &self.folder, slice::from_ref(opened));
        }
        route.dialogs.attach(connection, opened);
        route.tabs.push(opened.clone());
        self.sessions.insert(opened.tab.session.clone(), id);
    }

    fn ready(&mut self, connection: &mut Connection) {
        for route in self.contexts.values_mut() {
            route.dialogs.ready(connection);
        }
    }

    /// Hands the event to the guard and recorder of the tab's browser context. A context whose
    /// last tab went and whose job ended is forgotten.
    fn event(&mut self, connection: &mut Connection, event: &Event) {
        let detached = event.method == "Target.detachedFromTarget";
        let session = if detached {
            text(&event.params, "/sessionId")
        } else {
            event.session.as_deref()
        };
        let Some(session) = session else {
            return;
        };
        let Some(id) = self.sessions.get(session).cloned() else {
            return;
        };
        let Some(route) = self.contexts.get_mut(&id) else {
            return;
        };
        route.dialogs.event(connection, event);
        if let Some(recording) = &mut route.recording {
            recording.event(connection, event);
        }
        if detached {
            route.tabs.retain(|opened| opened.tab.session != session);
            self.sessions.remove(session);
            self.prune();
        }
    }

    fn answer(&mut self, id: u64, result: Answered<'_>) {
        let recordings = (self.contexts.values_mut()).filter_map(|route| route.recording.as_mut());
        for recording in recordings {
            recording.answer(id, result);
        }
    }

    /// Turns on the recorders jobs asked for in every tab they have open, and forgets the
    /// contexts of jobs that ended with no tab left.
    fn woken(&mut self, connection: &mut Connection) {
        let asked = mem::take(&mut self.jobs.routes().asked);
        for job in asked {
            self.arm_recorder(connection, &job);
        }
        self.prune();
        let _routes = self.jobs.routes();
        self.jobs.changed.notify_all();
    }
}

/// Tells the jobs that wait for the watch that it stopped.
impl Drop for Router {
    fn drop(&mut self) {
        self.jobs.routes().gone = true;
        self.jobs.changed.notify_all();
    }
}
