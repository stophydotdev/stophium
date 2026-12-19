//! Reading one page in a browser context: its status, document, final address and any bot
//! challenge on it.

use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::browser::context::BrowserContext;
use crate::browser::limit::{Budget, Limits};
use crate::browser::page;
use crate::browser::tab::{self, Attached, Tab};
use crate::cdp::frame::Frame;
use crate::cdp::{Connection, eval, text};
use crate::failure::{Code, Failure, Result};
use crate::net::challenge::{self, Challenge};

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

impl BrowserContext<'_> {
    /// Loads `url` in a new tab of this context and reads it, all within `deadline`. A bot
    /// challenge is waited on for the context's challenge wait, then reported, never failed on.
    /// The tab stays open until the next read or until the context drops.
    ///
    /// # Errors
    /// Returns an error if the page fails to load in time, its renderer passes the memory cap,
    /// or the browser is gone.
    pub fn read(&self, url: &str, deadline: Duration) -> Result<Loaded> {
        let started = Instant::now();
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
        budget.begin(limits, self.browser.process.pid().as_raw_nonzero().get());
        connection.spend(Rc::clone(&budget));
        let tab = tab::create(&mut connection, "about:blank", Some(&self.id), false);
        let loaded = tab.and_then(|tab| {
            let loaded = self.load(&tab, url, started + deadline);
            self.last.replace(Some(tab));
            loaded
        });
        let stopped = budget.stop(matches!(&loaded, Err(failure) if failure.code == Code::Limit));
        connection.spend(Rc::new(Budget::default()));
        stopped.and(loaded)
    }

    fn load(&self, tab: &Tab, url: &str, ends: Instant) -> Result<Loaded> {
        let connection = &mut self.browser.connection.clone();
        let attached = tab::attach(connection, tab)?;
        if let Some(timezone) = &self.timezone {
            let zone = json!({"timezoneId": timezone});
            let session = Some(attached.session.as_str());
            connection.call("Emulation.setTimezoneOverride", zone, session)?;
        }
        let response = page::goto(connection, &attached, url)?;
        let status = response
            .as_ref()
            .and_then(|response| response.get("status"));
        let status = status
            .and_then(Value::as_u64)
            .and_then(|status| u16::try_from(status).ok());
        let wait = ends
            .saturating_duration_since(Instant::now())
            .min(self.challenge_wait);
        let challenge = challenge::landed(connection, &attached, response, wait)?;
        let html = outer_html(connection, &attached)?;
        let info = json!({"targetId": tab.id});
        let info = connection.call("Target.getTargetInfo", info, None)?;
        Ok(Loaded {
            status: status.unwrap_or(0),
            url: text(&info, "/targetInfo/url")
                .unwrap_or_default()
                .to_owned(),
            html,
            challenge: challenge.map(|(shown, _)| shown),
        })
    }
}

fn outer_html(connection: &Connection, tab: &Attached) -> Result<String> {
    let mut frame = Frame::main(connection.clone(), tab.clone());
    let result = eval::evaluate(&mut frame, "document.documentElement.outerHTML")?;
    let html = eval::value(&result);
    let missing = || Failure::new(Code::Protocol, "the page has no document");
    html.as_str().map(str::to_owned).ok_or_else(missing)
}
