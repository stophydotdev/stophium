//! Every error the CLI reports: a stable code, whether the action ran, and what to do next.

use std::fmt;
use std::path::Path;

use serde_json::{Value, json};

/// Declares [`Code`] from one table: each variant, its name after `stophium.`, and its hint.
macro_rules! codes {
    ($($code:ident $name:literal $next:literal)*) => {
        /// What kind of thing went wrong. Agents branch on these, so names never change.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Code {
            $($code,)*
        }

        impl Code {
            fn name(self) -> &'static str {
                match self {
                    $(Self::$code => concat!("stophium.", $name),)*
                }
            }

            fn next(self) -> &'static str {
                match self {
                    $(Self::$code => $next,)*
                }
            }
        }
    };
}

codes! {
    Usage "usage" "Fix the command; see `stophium <command> --help`."
    Launch "launch" "Point STOPHIUM_CHROME or --chrome at the browser binary."
    Connection "connection" "The browser is gone; `stophium open <url>` starts a new one."
    Protocol "protocol" "Check the tab with `stophium tab list`, then retry once."
    Navigation "navigation" "Check the address, the network and the proxy."
    Timeout "timeout" "It may still finish: check the page before you repeat it."
    NoSession "no_session" "Start one with `stophium open <url>`."
    NoTab "no_tab" "Pick a tab from `stophium tab list`."
    NoContext "no_context"
        "Make it with `stophium context new <name>`; `stophium context list` lists them."
    Io "io" "Check the path and its permissions."
    StaleRef "stale_ref" "Snapshot again and use its refs."
    NotFound "not_found" "Snapshot, then act on a ref from it."
    Hidden "hidden" "Scroll to it or open what holds it, then retry."
    Disabled "disabled" "Do what enables it first, such as filling the fields it needs."
    Covered "covered" "Close what covers it, such as a dialog or a cookie banner, then retry."
    NotEditable "not_editable" "Pick an element that takes this action; snapshot shows roles."
    Denied "denied"
        "Do not retry. Only the user can start a session with the `--allow` this needs."
    Limit "limit"
        "The page needs more than the session's `--limit` allows. Open a lighter page; only the user can raise the limit."
    NotRecording "not_recording"
        "Start one with `stophium record start` or `stophium trace start`."
    Challenged "challenged"
        "Never try to solve it. Reach the same information another way, such as the item's own page instead of a search, or retry later."
    Proxy "proxy"
        "Check the proxy address and login. --no-geo skips the exit lookup; then set --timezone, --locale and --webrtc-ip yourself."
    Lists "lists" "Check the network and HTTPS_PROXY, then run `stophium lists update`."
    NoKey "no_key"
        "Unlock the OS keychain, or set STOPHIUM_KEY to 64 hex characters (`openssl rand -hex 32`)."
    WrongKey "wrong_key"
        "The file was sealed with another key. Set STOPHIUM_KEY to that key, or save the file again."
    NoAuth "no_auth" "List saved logins with `stophium auth list`."
    Login "login"
        "Look at the page with `stophium screenshot`. Name the fields with --username-selector, --password-selector or --submit-selector."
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
    /// What to do now, when this failure needs other advice than its code gives.
    pub(crate) next: Option<String>,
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
            next: None,
        }
    }

    /// The failure with `next` as what to do now, in place of its code's advice.
    pub(crate) fn advising(self, next: impl Into<String>) -> Self {
        Self {
            next: Some(next.into()),
            ..self
        }
    }

    fn next(&self) -> &str {
        self.next.as_deref().unwrap_or(self.code.next())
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

    /// How `ran` reads in JSON and in text, where a failure says nothing when no action ran.
    fn ran(&self) -> (&'static str, &'static str) {
        match self.ran {
            Ran::No => ("no", ""),
            Ran::Maybe => ("maybe", " (the action may have run)"),
            Ran::Yes => ("yes", " (the action ran)"),
        }
    }

    pub(crate) fn json(&self) -> Value {
        let (code, ran, next) = (self.code.name(), self.ran().0, self.next());
        let mut error = json!({"code": code, "ran": ran, "message": self.message, "next": next});
        if let (Some(fields), Some(Value::Object(extra))) = (error.as_object_mut(), &self.extra) {
            fields.extend(extra.clone());
        }
        json!({ "error": error })
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (code, ran, next) = (self.code.name(), self.ran().1, self.next());
        write!(f, "{code}: {}{ran}\nnext: {next}", self.message)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Code, Failure, Ran};

    #[test]
    fn a_failure_says_its_code_whether_it_ran_and_what_next() {
        let failure = Failure::maybe_ran(Code::Timeout, "load https://example.com");
        let next = "It may still finish: check the page before you repeat it.";
        let text = "stophium.timeout: load https://example.com (the action may have run)";
        assert_eq!(failure.to_string(), format!("{text}\nnext: {next}"));
        let error = json!({"code": "stophium.timeout", "ran": "maybe",
            "message": "load https://example.com", "next": next});
        assert_eq!(failure.json()["error"], error);
        let nothing_ran = Failure::new(Code::NoSession, "x");
        assert_eq!(nothing_ran.json()["error"]["ran"], "no");
        let start = "Start one with `stophium open <url>`.";
        assert_eq!(
            nothing_ran.to_string(),
            format!("stophium.no_session: x\nnext: {start}")
        );
    }

    #[test]
    fn a_failure_can_advise_other_than_its_code() {
        let failure = Failure::new(Code::Covered, "x").advising("Snapshot, then retry.");
        assert_eq!(failure.json()["error"]["next"], "Snapshot, then retry.");
        assert!(
            failure
                .to_string()
                .ends_with("\nnext: Snapshot, then retry.")
        );
    }

    #[test]
    fn the_skill_and_mcp_instructions_name_every_note_that_an_action_ran() {
        for ran in [Ran::Maybe, Ran::Yes] {
            let failure = Failure {
                ran,
                ..Failure::new(Code::Timeout, "x")
            };
            let note = failure.ran().1.trim();
            assert!(include_str!("../skills/core.md").contains(note), "{note}");
            assert!(crate::mcp::INSTRUCTIONS.contains(note), "{note}");
        }
    }
}
