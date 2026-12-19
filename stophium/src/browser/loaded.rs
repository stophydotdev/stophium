//! Reading one page in a browser context: its status, document, final address and any bot
//! challenge on it, and the context's cookies and localStorage when asked.

use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Value, json};

use crate::browser::context::BrowserContext;
use crate::browser::limit::{Budget, Limits, deadline_after};
use crate::browser::page;
use crate::browser::tab::{self, Attached, Tab};
use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};
use crate::net::challenge::{self, Challenge};
use crate::state::{Item, Origin, State, cookies};

mod settle;

/// A read of the page, and the context's cookies when the read asked for state.
type Shoot = (Shot, Option<Vec<cookies::Cookie>>);

/// How long a read waits for the load event once the document is parsed.
const LOAD_AFTER_PARSED: Duration = Duration::from_secs(1);

/// A page a read loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    /// The HTTP status the document came with, or 0 when no response came, as for `data:`.
    pub status: u16,
    /// The address the tab shows once the read ends, after redirects.
    pub url: String,
    /// The document as HTML, `document.documentElement.outerHTML`.
    pub html: String,
    /// The bot challenge the page showed, if any, and whether it cleared by itself.
    pub challenge: Option<Challenge>,
}

/// What one `Runtime.evaluate` reads off the page: its HTML, title and address, with
/// `state` its origin and localStorage, the status its document came with, 0 when
/// unknown, and how many characters of text its body holds.
#[derive(Deserialize)]
struct Shot(
    String,
    String,
    String,
    Option<(String, Vec<(String, String)>)>,
    u16,
    u64,
);

#[derive(Deserialize)]
struct Evaluated {
    result: Option<Remote>,
    #[serde(rename = "exceptionDetails")]
    thrown: Option<IgnoredAny>,
}

impl Evaluated {
    /// What the page gave back, unless the expression threw or the page has no document.
    fn shot(self) -> Result<Shot> {
        let value = self.result.and_then(|result| result.value);
        let value = value.filter(|_| self.thrown.is_none());
        value.ok_or_else(|| Failure::new(Code::Protocol, "the page has no document"))
    }
}

#[derive(Deserialize)]
struct Remote {
    value: Option<Shot>,
}

impl BrowserContext<'_> {
    /// Loads `url` in a new tab of this context and reads it, all within `deadline`. A bot
    /// challenge is waited on for the context's challenge wait, then reported, never failed on.
    /// The tab stays open until the next read or until the context drops.
    ///
    /// # Errors
    /// Returns an error if the page fails to load in time, its renderer passes the memory cap,
    /// or the browser is gone.
    pub fn read(&self, url: &str, deadline: Duration) -> Result<Loaded> {
        self.read_with(url, deadline, false)
            .map(|(loaded, _)| loaded)
    }

    /// [`BrowserContext::read`], with the context's cookies and the page's localStorage when
    /// `state`, read in the same round trip as the page.
    pub(crate) fn read_with(
        &self,
        url: &str,
        deadline: Duration,
        state: bool,
    ) -> Result<(Loaded, Option<State>)> {
        let ends = deadline_after(deadline)?;
        let mut connection = self.browser.connection.clone();
        if let Some(last) = self.last.take() {
            tab::close(&mut connection, &last).ok();
        }
        let budget = Rc::new(Budget::default());
        let limits = Limits {
            time: Some(deadline),
            memory: self.browser.memory,
            bytes: None,
        };
        budget.begin(limits, self.browser.group);
        connection.spend(Rc::clone(&budget));
        let tab = tab::create(&mut connection, "about:blank", Some(&self.id), false);
        let loaded = tab.and_then(|tab| {
            let loaded = self.load(&tab, url, (ends, state));
            connection.guard(None);
            self.last.replace(Some(tab));
            loaded
        });
        let stopped = budget.stop(matches!(&loaded, Err(failure) if failure.code == Code::Limit));
        connection.spend(Rc::new(Budget::default()));
        stopped.and(loaded)
    }

    /// Sets the tab up in one batch, loads `url`, and reads the page in one more round trip,
    /// all before `ends`, with the context's state when `state`.
    fn load(
        &self,
        tab: &Tab,
        url: &str,
        (ends, state): (Instant, bool),
    ) -> Result<(Loaded, Option<State>)> {
        let connection = &mut self.browser.connection.clone();
        let attached = Attached {
            session: connection.attach(&tab.id)?,
            id: tab.id.clone(),
        };
        let _watching = self.emulation.watch(connection, &attached.session);
        connection.guard(Some(&attached.session));
        let mut setup = vec![("Page.enable", json!({})), ("Inspector.enable", json!({}))];
        setup.extend(self.emulation.calls());
        setup.push(("Page.setLifecycleEventsEnabled", json!({"enabled": true})));
        setup.push(("Network.enable", json!({})));
        connection.pipeline(setup, Some(&attached.session))?;
        let (response, document) =
            page::navigate(connection, &attached, url, Some(LOAD_AFTER_PARSED))?;
        let status = response
            .as_ref()
            .and_then(|response| response.get("status"));
        let status = status.and_then(Value::as_u64);
        let status = status.and_then(|status| u16::try_from(status).ok());
        let (mut shot, mut cookies) = self.shoot(connection, &attached, state)?;
        let shows = |read: &Shot| {
            let title = &read.1;
            response
                .as_ref()
                .is_none_or(|response| challenge::may_show(title, response))
        };
        if settle::hollow(&shot) && !shows(&shot) {
            (shot, cookies) =
                self.settle(connection, &attached, (ends, state, document.as_deref()))?;
        }
        let wait = ends
            .saturating_duration_since(Instant::now())
            .min(self.challenge_wait);
        let shows = shows(&shot);
        let challenge = if shows {
            challenge::landed_shown(connection, &attached, response, wait)?
        } else {
            None
        };
        if challenge.is_some() {
            (shot, cookies) = self.shoot(connection, &attached, state)?;
        }
        let Shot(html, _, address, stored, last, _) = shot;
        let status = match challenge {
            Some(_) if last != 0 => Some(last),
            _ => status,
        };
        let saved = cookies.map(|cookies| State {
            cookies,
            origins: stored.and_then(origin).into_iter().collect(),
        });
        let loaded = Loaded {
            status: status.unwrap_or(0),
            url: address,
            html,
            challenge: challenge.map(|(shown, _)| shown),
        };
        Ok((loaded, saved))
    }

    /// The page's HTML, title and address in one `Runtime.evaluate` in its main world, and
    /// with `state` its localStorage and the context's cookies, asked for at the same time.
    fn shoot(&self, connection: &mut Connection, tab: &Attached, state: bool) -> Result<Shoot> {
        let expression = format!(
            "(() => {{ let stored = null; if ({state}) {{ try {{ stored = [location.origin, \
             Object.entries(localStorage)]; }} catch (_) {{}} }} const root = \
             document.documentElement; const loaded = performance.getEntriesByType('navigation')[0]; \
             return [root ? root.outerHTML : '', document.title, location.href, stored, \
             (loaded && loaded.responseStatus) || 0, \
             document.body ? document.body.textContent.length : 0]; }})()"
        );
        let evaluate = json!({"expression": expression, "returnByValue": true});
        let session = Some(tab.session.as_str());
        if !state {
            let evaluated: Evaluated = connection.call_as("Runtime.evaluate", evaluate, session)?;
            return Ok((evaluated.shot()?, None));
        }
        let cookies = json!({"browserContextId": self.id});
        let [evaluated, cookies] = connection.together_at([
            ("Runtime.evaluate", evaluate, session),
            ("Storage.getCookies", cookies, None),
        ])?;
        let evaluated: Evaluated = serde_json::from_value(evaluated?)
            .map_err(|error| Failure::new(Code::Protocol, format!("Runtime.evaluate: {error}")))?;
        Ok((evaluated.shot()?, Some(cookies::parse(cookies?)?)))
    }
}

/// The localStorage of a web origin, if it has any.
fn origin((origin, items): (String, Vec<(String, String)>)) -> Option<Origin> {
    let web = origin.starts_with("http://") || origin.starts_with("https://");
    let items: Vec<Item> = items
        .into_iter()
        .map(|(name, value)| Item { name, value })
        .collect();
    (web && !items.is_empty()).then_some(Origin { origin, items })
}
