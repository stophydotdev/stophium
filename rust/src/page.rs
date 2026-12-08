//! A tab: navigate, read, run script and capture it.

use std::cell::Cell;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::browser::Browser;
use crate::error::{Error, Result};

/// How long `goto` waits for the page's load event.
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);

const CONTENT: &str = "(() => { const d = document.doctype; \
    return (d ? new XMLSerializer().serializeToString(d) : '') + document.documentElement.outerHTML; })()";

/// A tab in a [`Browser`].
///
/// Script runs in an isolated world, never the page's own: the page cannot see it, and it
/// sees the DOM but not the page's JavaScript variables. stophium never enables the
/// `Runtime` domain, because pages detect it.
pub struct Page<'b> {
    pub(crate) browser: &'b Browser,
    target: String,
    pub(crate) session: String,
    pub(crate) frame: String,
    pub(crate) world: Cell<Option<i64>>,
    pub(crate) mouse: Cell<(f64, f64)>,
}

impl<'b> Page<'b> {
    pub(crate) fn attach(browser: &'b Browser, target: String) -> Result<Self> {
        let attached = browser.call(
            "Target.attachToTarget",
            json!({"targetId": target, "flatten": true}),
            None,
        )?;
        let session = text(&attached, "sessionId", "Target.attachToTarget")?;
        let call = |method: &str, params: Value| browser.call(method, params, Some(&session));
        call("Page.enable", json!({}))?;
        call("Page.setLifecycleEventsEnabled", json!({"enabled": true}))?;
        let tree = call("Page.getFrameTree", json!({}))?;
        let frame = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Page("Page.getFrameTree returned no main frame".to_owned()))?
            .to_owned();
        Ok(Self {
            browser,
            target,
            session,
            frame,
            world: Cell::new(None),
            mouse: Cell::new((0.0, 0.0)),
        })
    }

    /// Opens `url` and waits for its load event.
    ///
    /// # Errors
    ///
    /// [`Error::Page`] when the navigation fails, such as `net::ERR_NAME_NOT_RESOLVED`, and
    /// [`Error::Timeout`] when the page does not load in 30 seconds.
    pub fn goto(&self, url: &str) -> Result<()> {
        let navigated = self.call("Page.navigate", json!({"url": url}))?;
        if let Some(failure) = navigated
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|failure| !failure.is_empty())
        {
            return Err(Error::Page(format!("{url}: {failure}")));
        }
        let Some(loader) = navigated.get("loaderId").and_then(Value::as_str) else {
            return Ok(());
        };
        self.browser.wait_for(
            |event| {
                event.method == "Page.lifecycleEvent"
                    && event.session.as_deref() == Some(&self.session)
                    && event.params.get("name").and_then(Value::as_str) == Some("load")
                    && event.params.get("frameId").and_then(Value::as_str) == Some(&self.frame)
                    && event.params.get("loaderId").and_then(Value::as_str) == Some(loader)
            },
            LOAD_TIMEOUT,
            &format!("load {url}"),
        )?;
        Ok(())
    }

    /// The page's HTML as it is now, after scripts ran, with its doctype.
    ///
    /// # Errors
    ///
    /// [`Error::Page`] when there is no document to read.
    pub fn content(&self) -> Result<String> {
        string(self.evaluate(CONTENT)?)
    }

    /// The address of the page.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is gone.
    pub fn url(&self) -> Result<String> {
        string(self.evaluate("location.href")?)
    }

    /// The page's `<title>`.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is gone.
    pub fn title(&self) -> Result<String> {
        string(self.evaluate("document.title")?)
    }

    /// Runs a JavaScript expression and returns its value as JSON, awaiting a promise.
    /// `undefined` and values JSON cannot hold become `null`.
    ///
    /// # Errors
    ///
    /// [`Error::Page`] with the exception when the expression throws.
    pub fn evaluate(&self, expression: &str) -> Result<Value> {
        let run = |context: i64| {
            self.call(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "contextId": context,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
            )
        };
        let evaluated = match run(self.world()?) {
            Err(Error::Protocol { message, .. }) if message.contains("context") => {
                self.world.set(None);
                run(self.world()?)?
            }
            other => other?,
        };
        if let Some(exception) = evaluated.get("exceptionDetails") {
            let description = exception
                .pointer("/exception/description")
                .or_else(|| exception.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("script threw");
            return Err(Error::Page(description.to_owned()));
        }
        Ok(evaluated
            .pointer("/result/value")
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// A PNG of the visible part of the page.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when Chromium cannot capture the tab.
    pub fn screenshot(&self) -> Result<Vec<u8>> {
        let captured = self.call("Page.captureScreenshot", json!({"format": "png"}))?;
        let data = text(&captured, "data", "Page.captureScreenshot")?;
        STANDARD
            .decode(data)
            .map_err(|error| Error::Page(format!("screenshot: {error}")))
    }

    /// Closes the tab.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is already gone.
    pub fn close(self) -> Result<()> {
        self.browser
            .call("Target.closeTarget", json!({"targetId": self.target}), None)?;
        Ok(())
    }

    /// The isolated world for script in the current document. Navigation destroys it, and
    /// `evaluate` makes a new one when Chromium reports the old one gone.
    pub(crate) fn world(&self) -> Result<i64> {
        if let Some(world) = self.world.get() {
            return Ok(world);
        }
        let created = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId": self.frame, "worldName": ""}),
        )?;
        let world = created
            .get("executionContextId")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                Error::Page("Page.createIsolatedWorld returned no context".to_owned())
            })?;
        self.world.set(Some(world));
        Ok(world)
    }

    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.browser.call(method, params, Some(&self.session))
    }
}

fn text(reply: &Value, field: &str, method: &str) -> Result<String> {
    reply
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::Page(format!("{method} returned no {field}")))
}

fn string(value: Value) -> Result<String> {
    match value {
        Value::String(text) => Ok(text),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::Array(_)
        | Value::Object(_)) => Err(Error::Page(format!("expected a string, got {other}"))),
    }
}
