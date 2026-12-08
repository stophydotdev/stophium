//! What can go wrong while starting or driving the browser.

use std::fmt;

/// An error from starting or driving stophium.
#[derive(Debug)]
pub enum Error {
    /// Chromium did not start, or exited before DevTools was ready.
    Launch(String),
    /// The DevTools connection could not be opened, or it broke.
    Connection(String),
    /// Chromium rejected a DevTools command.
    Protocol {
        /// The DevTools method, such as `Page.navigate`.
        method: String,
        /// Chromium's reason.
        message: String,
    },
    /// A navigation failed or page code threw.
    Page(String),
    /// What the browser was waiting for did not happen in time.
    Timeout(String),
    /// A model provider could not be reached, refused the request, or sent an answer that
    /// could not be read. The text never includes request headers or API keys.
    Model(String),
}

/// The result of every fallible stophium call.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Launch(message) => write!(f, "launch: {message}"),
            Self::Connection(message) => write!(f, "devtools connection: {message}"),
            Self::Protocol { method, message } => write!(f, "{method}: {message}"),
            Self::Page(message) => write!(f, "page: {message}"),
            Self::Timeout(what) => write!(f, "timed out: {what}"),
            Self::Model(message) => write!(f, "model: {message}"),
        }
    }
}

impl std::error::Error for Error {}
