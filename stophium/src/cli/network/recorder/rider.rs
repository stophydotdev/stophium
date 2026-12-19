//! The recorder as a rider on a plain command's connection: it turns on `Network` and `Log` in
//! each tab with the dialog guard, reads what they report as the connection reads it, and
//! fetches the bodies of the requests that matched once the guard has let the tabs go.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use super::{Recording, SETTLE_LIMIT, Shared, lock, quiet};
use crate::browser::tab::{self, Attached};
use crate::cdp::{Answered, Call, Event, Outbox, text};
use crate::cli::dialog::{self, Rider};

/// A recorder riding the command's dialog guard, and what it shares with the command.
pub(crate) struct Riding(Arc<Mutex<Shared>>);

impl Riding {
    /// Records on the connection of the command's dialog guard, writing to `folder` and
    /// matching `patterns`; `None` when no guard waits for the command to connect.
    pub(crate) fn start(folder: PathBuf, patterns: &[String]) -> Option<Self> {
        let recording = Recording::new(folder);
        let shared = Arc::clone(&recording.shared);
        {
            let known = &mut lock(&shared).patterns;
            known.extend_from_slice(patterns);
            known.sort();
            known.dedup();
        }
        dialog::ride(Rc::new(RefCell::new(recording))).then_some(Self(shared))
    }

    /// Reads the connection until no matched request is open and none started or finished
    /// for a while, as [`super::settle`] waits.
    pub(crate) fn settle(&self) {
        let begun = Instant::now();
        dialog::pump(SETTLE_LIMIT, || quiet(&self.0, begun));
    }
}

impl Rider for Recording {
    fn calls(&self) -> Vec<Call> {
        vec![("Network.enable", json!({})), ("Log.enable", json!({}))]
    }

    fn attach(&mut self, tab: &Attached) {
        let short = tab::short(&tab.id).to_owned();
        self.tabs.insert(tab.session.clone(), short);
    }

    fn event(&mut self, out: &mut dyn Outbox, event: &Event) {
        let params = &event.params;
        let session = event.session.clone().unwrap_or_default();
        let id = text(params, "/requestId").unwrap_or_default();
        match event.method.as_str() {
            "Target.detachedFromTarget" => self.detached(text(params, "/sessionId")),
            "Network.requestWillBeSent" => self.sent(id, session, params),
            "Network.responseReceived" => self.responded(id, params),
            "Network.loadingFinished" | "Network.loadingFailed" => self.ask(out, id, params),
            "Log.entryAdded" => self.logged(&session, params),
            _ => {}
        }
    }

    fn answer(&mut self, id: u64, result: Answered<'_>) -> bool {
        let Some(finished) = self.bodies.remove(&id) else {
            return false;
        };
        let reply = result.ok().and_then(|text| serde_json::from_str(text).ok());
        self.written(finished, &reply.unwrap_or_default());
        true
    }

    fn busy(&self) -> bool {
        !self.bodies.is_empty()
    }
}

impl Recording {
    /// Ends a request as [`Recording::ended`] does, then asks for the body of one that
    /// matched, without waiting: [`Rider::answer`] writes it.
    fn ask(&mut self, out: &mut dyn Outbox, id: &str, params: &Value) {
        let Some(finished) = self.ended(id, params) else {
            return;
        };
        let asked = finished.body().map(|(method, asked, session)| {
            let session = session.to_owned();
            out.post(method, asked, Some(&session))
        });
        match asked {
            Some(Ok(call)) => {
                self.bodies.insert(call, finished);
            }
            Some(Err(_)) | None => self.written(finished, &Value::Null),
        }
    }
}
