//! What a context tells its pages apart from the rest of the browser: its language and time
//! zone. They are set on each tab before it loads, and on every iframe and worker the tab
//! starts as that target starts, before its first script runs, so one browser serves contexts
//! from many countries and no frame shows the browser's own.

#[cfg(test)]
mod tests;

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::cdp::{Answered, Connection, Event, Inline, Outbox, text};

/// The children of a target, paused as they start until they took the context's overrides.
const CHILDREN: &str = "Target.setAutoAttach";

/// A context's language and time zone, as the calls that set them on one target.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Emulation {
    calls: Vec<(&'static str, Value)>,
}

impl Emulation {
    /// The overrides for `locale`, such as `de-DE`, and the IANA `timezone`; none for `None`.
    pub(crate) fn new(locale: Option<&str>, timezone: Option<&str>) -> Self {
        let mut calls = Vec::new();
        if let Some(timezone) = timezone {
            calls.push((
                "Emulation.setTimezoneOverride",
                json!({"timezoneId": timezone}),
            ));
        }
        if let Some(locale) = locale {
            let languages = accept_language(locale);
            calls.push(("Emulation.setLocaleOverride", json!({"locale": locale})));
            let agent = json!({"userAgent": "", "acceptLanguage": languages});
            calls.push(("Emulation.setUserAgentOverride", agent));
        }
        Self { calls }
    }

    /// The calls that set the overrides on a tab, and have Chromium pause each iframe and
    /// worker the tab starts until [`Emulation::watch`] set them there too; none for a
    /// context that overrides nothing. They go in one batch with the tab's other setup.
    pub(crate) fn calls(&self) -> Vec<(&'static str, Value)> {
        if self.calls.is_empty() {
            return Vec::new();
        }
        let mut calls = self.calls.clone();
        calls.push((CHILDREN, children()));
        calls
    }

    /// Sets the overrides on every child target of the tab `session` that starts while
    /// `connection` reads, until the returned guard drops: a target whose parent's session is
    /// the tab's or a child's. An iframe that starts once nothing reads stays paused until
    /// something does.
    pub(crate) fn watch(&self, connection: &Connection, session: &str) -> Watching {
        let mut connection = connection.clone();
        if self.calls.is_empty() {
            return Watching(None);
        }
        let inner = connection.take_inline();
        connection.set_inline(Box::new(Children {
            sessions: HashSet::from([session.to_owned()]),
            calls: self.calls.clone(),
            posted: HashSet::new(),
            inner,
        }));
        Watching(Some(connection))
    }
}

/// Restores the connection's earlier inline handler when it drops.
pub(crate) struct Watching(Option<Connection>);

impl Drop for Watching {
    fn drop(&mut self) {
        let Some(connection) = &mut self.0 else {
            return;
        };
        let Some(mut children) = connection.take_inline() else {
            return;
        };
        let inner = children.release();
        if let Some(inner) = inner {
            connection.set_inline(inner);
        }
    }
}

/// `Accept-Language` for a locale, as Chromium derives it from its own language: `de-DE`
/// becomes `de-DE,de`, and Chromium weighs each after the first.
fn accept_language(locale: &str) -> String {
    match locale.split_once('-') {
        Some((language, _)) => format!("{locale},{language}"),
        None => locale.to_owned(),
    }
}

fn children() -> Value {
    json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true})
}

/// The inline handler that sets the overrides on each child target as it attaches.
struct Children {
    /// The tab's session and those of its children, whose own children are ours too.
    sessions: HashSet<String>,
    calls: Vec<(&'static str, Value)>,
    /// The calls it sent, whose answers it takes.
    posted: HashSet<u64>,
    /// The handler that was there before, which gets everything else.
    inner: Option<Box<dyn Inline>>,
}

impl Inline for Children {
    fn event(&mut self, out: &mut dyn Outbox, event: &Event) -> bool {
        let parent = event
            .session
            .as_ref()
            .is_some_and(|parent| self.sessions.contains(parent));
        let session = text(&event.params, "/sessionId").map(str::to_owned);
        let new = session
            .as_ref()
            .is_some_and(|session| !self.sessions.contains(session));
        let ours = event.method == "Target.attachedToTarget" && parent && new;
        let Some(session) = session.filter(|_| ours) else {
            return self
                .inner
                .as_mut()
                .is_some_and(|inner| inner.event(out, event));
        };
        self.sessions.insert(session.clone());
        let resume = [
            (CHILDREN, children()),
            ("Runtime.runIfWaitingForDebugger", json!({})),
        ];
        let calls = self.calls.clone().into_iter().chain(resume);
        let posted =
            calls.filter_map(|(method, params)| out.post(method, params, Some(&session)).ok());
        self.posted.extend(posted.collect::<Vec<_>>());
        true
    }

    fn answer(&mut self, out: &mut dyn Outbox, id: u64, result: Answered<'_>) -> bool {
        if self.posted.remove(&id) {
            return true;
        }
        self.inner
            .as_mut()
            .is_some_and(|inner| inner.answer(out, id, result))
    }

    fn keeps(&self, method: &str) -> bool {
        self.inner.as_ref().is_some_and(|inner| inner.keeps(method))
    }

    fn release(&mut self) -> Option<Box<dyn Inline>> {
        self.inner.take()
    }
}
