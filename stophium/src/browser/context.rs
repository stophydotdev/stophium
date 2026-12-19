//! Browser contexts: isolated jobs in one browser, each with its own cookies, storage, cache
//! and proxy.

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::browser::Browser;
use crate::browser::emulate::Emulation;
use crate::browser::tab::Tab;
use crate::cdp::{Connection, field};
use crate::failure::{Code, Failure, Result};
use crate::net::proxy::{self, Bytes, Local, Lookup, Upstream};
use crate::state::{self, State};

/// How long [`BrowserContext::close`] waits for the proxy's connections to end.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// How long closing a context waits for the browser to answer.
const DISPOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// How to make a browser context. `Context::default()` has no proxy, and the browser's time
/// zone and language.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Context {
    /// The proxy for this context only: `http://user:pass@host:port` or
    /// `socks5://user:pass@host:port`, login optional. It runs through a relay in this process.
    pub proxy: Option<String>,
    /// The IANA time zone the context's pages report, such as `America/New_York`. With a proxy
    /// and none given, the proxy's exit picks it.
    pub timezone: Option<String>,
    /// The language the context's pages report, such as `de-DE`: `navigator.language` and
    /// `navigator.languages`, Intl formats and `Accept-Language`, in every frame and worker.
    /// With a proxy and neither this nor `timezone` given, the country of the proxy's exit
    /// picks it; with `timezone` given, the browser's own language stays.
    pub locale: Option<String>,
    /// Skips the exit lookup that matches the time zone and language to the proxy.
    pub no_geo: bool,
    /// How long a read waits for a bot challenge to clear by itself, within its deadline.
    /// 15 seconds when `None`.
    pub challenge_wait: Option<Duration>,
}

/// A browser context. Dropping it closes its tabs and forgets its cookies.
pub struct BrowserContext<'browser> {
    pub(crate) browser: &'browser Browser,
    pub(crate) id: String,
    pub(crate) emulation: Emulation,
    pub(crate) challenge_wait: Duration,
    /// The tab of the last read, kept so [`BrowserContext::state`] reads its localStorage.
    pub(crate) last: RefCell<Option<Tab>>,
    relay: Option<Local>,
}

impl Browser {
    /// Makes an isolated context with its own cookies and proxy.
    ///
    /// # Errors
    /// Returns an error if the proxy address is invalid, its exit lookup fails, or the browser
    /// cannot make the context.
    pub fn context(&self, context: Context) -> Result<BrowserContext<'_>> {
        let usage = |error| Failure::new(Code::Usage, error);
        let upstream = context.proxy.as_deref().map(Upstream::parse).transpose();
        let upstream = upstream.map_err(usage)?;
        let (mut timezone, mut locale) = (context.timezone, context.locale);
        let unknown = timezone.is_none() && !context.no_geo;
        if let Some(upstream) = upstream.as_ref().filter(|_| unknown) {
            let exit = Lookup::geojs().exit(upstream)?;
            timezone = Some(exit.timezone);
            locale = locale.or_else(|| Some(proxy::locale(&exit.country_code)));
        }
        let relay = upstream.as_ref().map(Local::start).transpose();
        let relay = relay.map_err(|error| Failure::new(Code::Proxy, error))?;
        let server = relay.as_ref().map(|relay| relay.upstream().server());
        let id = create(&mut self.connection.clone(), server.as_deref(), true)?;
        Ok(BrowserContext {
            browser: self,
            id,
            emulation: Emulation::new(locale.as_deref(), timezone.as_deref()),
            challenge_wait: context.challenge_wait.unwrap_or(Duration::from_secs(15)),
            last: RefCell::new(None),
            relay,
        })
    }
}

impl BrowserContext<'_> {
    /// The bytes the context's proxy carried so far, TLS and the proxy handshake included, as
    /// a proxy that bills by the gigabyte counts them. Zero without a proxy.
    #[must_use]
    pub fn bytes(&self) -> Bytes {
        self.relay.as_ref().map_or_default(Local::bytes)
    }

    /// Closes the context and returns every byte its proxy carried, counted once its
    /// connections ended: a page keeps loading and sending after a read returns, and the
    /// proxy bills that too.
    #[must_use]
    pub fn close(mut self) -> Bytes {
        dispose(&mut self.browser.connection.clone(), &self.id).ok();
        self.id.clear();
        let relay = self.relay.take();
        relay.map_or_default(|relay| relay.finish(CLOSE_GRACE))
    }

    /// The context's cookies, and the localStorage of the page its last read shows, in
    /// Playwright's `storageState` format.
    ///
    /// # Errors
    /// Returns an error if the browser cannot list them.
    pub fn state(&self) -> Result<State> {
        let mut connection = self.browser.connection.clone();
        state::capture(&mut connection, Some(&self.id), Some(&self.id))
    }

    /// Sets `state`'s cookies in the context, and writes each origin's localStorage.
    pub(crate) fn load_state(&self, state: &State) -> Result<()> {
        let mut connection = self.browser.connection.clone();
        state::apply(&mut connection, Some(&self.id), state).map(drop)
    }
}

impl Drop for BrowserContext<'_> {
    fn drop(&mut self) {
        if !self.id.is_empty() {
            dispose(&mut self.browser.connection.clone(), &self.id).ok();
        }
        self.relay.take();
    }
}

/// Makes a browser context whose requests go through `proxy`, a server address without a
/// login, and returns its id. With `for_this_connection`, the browser disposes it once this
/// connection closes, so a read that fails or a process that dies leaves none behind; a
/// named context that later commands use again must not.
pub(crate) fn create(
    connection: &mut Connection,
    proxy: Option<&str>,
    for_this_connection: bool,
) -> Result<String> {
    let mut params = json!({"disposeOnDetach": for_this_connection});
    if let (Some(proxy), Some(fields)) = (proxy, params.as_object_mut()) {
        fields.insert("proxyServer".to_owned(), proxy.into());
    }
    let created = connection.call("Target.createBrowserContext", params, None)?;
    field(&created, "/browserContextId", "Target.createBrowserContext")
}

/// Closes every tab of the browser context `id` and forgets it, waiting at most
/// [`DISPOSE_TIMEOUT`] for the browser to say so: a hung browser must not hold the read that
/// ends, and a context made for this connection goes with it anyway.
pub(crate) fn dispose(connection: &mut Connection, id: &str) -> Result<()> {
    let method = "Target.disposeBrowserContext";
    let sent = connection.send(method, json!({"browserContextId": id}), None)?;
    connection.reply(sent, method, DISPOSE_TIMEOUT)?;
    Ok(())
}
