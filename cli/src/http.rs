//! The HTTPS client for stophium's own requests: the proxy exit lookup and filter lists.

use std::time::Duration;

use ureq::config::AutoHeaderValue;
use ureq::{Agent, Proxy};

/// An agent that sends only what each request needs: no `User-Agent`, `Accept` or
/// `Accept-Encoding`, and no cookies. With `proxy`, every request goes through it.
pub(crate) fn agent(proxy: Option<Proxy>, timeout: Duration) -> Agent {
    Agent::config_builder()
        .proxy(proxy)
        .user_agent(AutoHeaderValue::None)
        .accept(AutoHeaderValue::None)
        .accept_encoding(AutoHeaderValue::None)
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}
