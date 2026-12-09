//! Every error the CLI reports: a stable code, whether the action ran, and what to do next.

use std::fmt;
use std::path::Path;

use serde_json::{Value, json};

/// What kind of thing went wrong. Agents branch on these, so names never change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Code {
    Usage,
    Launch,
    Connection,
    Protocol,
    Navigation,
    Timeout,
    NoSession,
    NoTab,
    NoContext,
    Io,
    StaleRef,
    NotFound,
    Hidden,
    Disabled,
    Covered,
    NotEditable,
    Denied,
    Limit,
    NotRecording,
    Challenged,
    Proxy,
    Lists,
    NoKey,
    WrongKey,
    NoAuth,
    Login,
}

impl Code {
    fn name(self) -> &'static str {
        match self {
            Self::Usage => "stophium.usage",
            Self::Launch => "stophium.launch",
            Self::Connection => "stophium.connection",
            Self::Protocol => "stophium.protocol",
            Self::Navigation => "stophium.navigation",
            Self::Timeout => "stophium.timeout",
            Self::NoSession => "stophium.no_session",
            Self::NoTab => "stophium.no_tab",
            Self::NoContext => "stophium.no_context",
            Self::Io => "stophium.io",
            Self::StaleRef => "stophium.stale_ref",
            Self::NotFound => "stophium.not_found",
            Self::Hidden => "stophium.hidden",
            Self::Disabled => "stophium.disabled",
            Self::Covered => "stophium.covered",
            Self::NotEditable => "stophium.not_editable",
            Self::Denied => "stophium.denied",
            Self::Limit => "stophium.limit",
            Self::NotRecording => "stophium.not_recording",
            Self::Challenged => "stophium.challenged",
            Self::Proxy => "stophium.proxy",
            Self::Lists => "stophium.lists",
            Self::NoKey => "stophium.no_key",
            Self::WrongKey => "stophium.wrong_key",
            Self::NoAuth => "stophium.no_auth",
            Self::Login => "stophium.login",
        }
    }

    fn next(self) -> &'static str {
        match self {
            Self::Usage => "Fix the command; `stophium <command> --help` lists its options.",
            Self::Launch => "Check that STOPHIUM_CHROME or --chrome names the browser binary.",
            Self::Connection => {
                "The session's browser is gone. `stophium open <url>` starts a new one."
            }
            Self::Protocol => "Check the tab with `stophium tab list`, then retry once.",
            Self::Navigation => "Check the address, the network and the proxy.",
            Self::Timeout => {
                "It may still finish. Check `stophium get url` before you repeat the action."
            }
            Self::NoSession => "Start one with `stophium open <url>`.",
            Self::NoTab => "Pick a tab from `stophium tab list`.",
            Self::NoContext => {
                "Make it with `stophium context new <name>`; `stophium context list` lists them."
            }
            Self::Io => "Check the path and its permissions.",
            Self::StaleRef => "Take a new `stophium snapshot` and use its refs.",
            Self::NotFound => {
                "Take a new `stophium snapshot`, then check the selector against it or act on the element's ref."
            }
            Self::Hidden => {
                "Scroll to it or open what holds it, then check with `stophium is visible <ref>`."
            }
            Self::Disabled => "Do what enables it first, such as filling the fields it needs.",
            Self::Covered => {
                "Close what covers it, such as a dialog or a cookie banner, then retry."
            }
            Self::NotEditable => {
                "Pick an element that takes this action; `stophium snapshot` shows each one's role."
            }
            Self::Denied => {
                "Do not retry. Only the user can start a session with the `--allow` this needs."
            }
            Self::Limit => {
                "The page needs more than the session's `--limit` allows. Open a lighter page; only the user can raise the limit."
            }
            Self::NotRecording => {
                "Start one with `stophium record start` or `stophium trace start`."
            }
            Self::Challenged => {
                "Retry later, or `stophium close` and open it again with another `--os`, \
                 `--device` or `--proxy`. Never try to solve the challenge."
            }
            Self::Proxy => {
                "Check the proxy address and login. --no-geo skips the exit lookup; then set --timezone, --locale and --webrtc-ip yourself."
            }
            Self::Lists => "Check the network and HTTPS_PROXY, then run `stophium lists update`.",
            Self::NoKey => {
                "Unlock the OS keychain, or set STOPHIUM_KEY to 64 hex characters (`openssl rand -hex 32`)."
            }
            Self::WrongKey => {
                "The file was sealed with another key. Set STOPHIUM_KEY to that key, or save the file again."
            }
            Self::NoAuth => "List saved logins with `stophium auth list`.",
            Self::Login => {
                "Look at the page with `stophium screenshot`. Name the fields with --username-selector, --password-selector or --submit-selector."
            }
        }
    }
}

/// Whether the browser may have acted before the failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ran {
    /// Nothing reached the page: retrying is safe.
    No,
    /// The action was sent: look at the page before repeating it.
    Maybe,
    /// The action ran to its end, as a page that loaded but showed a bot challenge.
    Yes,
}

/// A failed command.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) code: Code,
    pub(crate) ran: Ran,
    pub(crate) message: String,
    /// More fields for the JSON error object, such as the challenge that stopped `open`.
    pub(crate) extra: Option<Value>,
}

/// The result of every fallible CLI step.
pub(crate) type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    /// A failure before anything reached the browser.
    pub(crate) fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            ran: Ran::No,
            message: message.into(),
            extra: None,
        }
    }

    /// A file operation on `path` that failed with `error`.
    pub(crate) fn io(path: &Path, error: impl fmt::Display) -> Self {
        Self::new(Code::Io, format!("{}: {error}", path.display()))
    }

    /// A failure after the action was sent.
    pub(crate) fn maybe_ran(code: Code, message: impl Into<String>) -> Self {
        Self {
            ran: Ran::Maybe,
            ..Self::new(code, message)
        }
    }

    pub(crate) fn json(&self) -> Value {
        let mut error = json!({
            "code": self.code.name(),
            "ran": match self.ran { Ran::No => "no", Ran::Maybe => "maybe", Ran::Yes => "yes" },
            "message": self.message,
            "next": self.code.next(),
        });
        if let (Some(fields), Some(Value::Object(extra))) = (error.as_object_mut(), &self.extra) {
            fields.extend(extra.clone());
        }
        json!({ "error": error })
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ran = match self.ran {
            Ran::No => "no action ran",
            Ran::Maybe => "the action may have run",
            Ran::Yes => "the action ran",
        };
        write!(
            f,
            "{}: {} ({ran})\nnext: {}",
            self.code.name(),
            self.message,
            self.code.next()
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Code, Failure};

    #[test]
    fn a_failure_says_its_code_whether_it_ran_and_what_next() {
        let failure = Failure::maybe_ran(Code::Timeout, "load https://example.com");
        assert_eq!(
            failure.to_string(),
            "stophium.timeout: load https://example.com (the action may have run)\n\
             next: It may still finish. Check `stophium get url` before you repeat the action."
        );
        assert_eq!(
            failure.json()["error"],
            json!({
                "code": "stophium.timeout",
                "ran": "maybe",
                "message": "load https://example.com",
                "next": "It may still finish. Check `stophium get url` before you repeat the action.",
            })
        );
        assert_eq!(
            Failure::new(Code::NoSession, "x").json()["error"]["ran"],
            "no"
        );
    }
}
