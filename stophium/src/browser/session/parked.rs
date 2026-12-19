//! A parked session as bytes the caller stores anywhere, so it wakes on any machine or pool.

use serde::{Deserialize, Serialize};

use crate::browser::Context;
use crate::failure::{Code, Failure, Result};
use crate::state::State;

/// Everything a parked session is: the settings its context is made with, its cookies and
/// localStorage, and the page it showed. Nothing of it stays in the process that parked it.
///
/// [`Parked::to_bytes`] holds the context's proxy login, if it has one, and the session's
/// cookies: store it as the secret it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Parked {
    /// The settings a context for it is made with.
    pub context: Context,
    /// Its cookies and localStorage.
    pub state: State,
    /// The page it showed, loaded again when it wakes; `None` before its first read.
    pub url: Option<String>,
}

impl Parked {
    /// A session that has read nothing yet, made with `context`.
    #[must_use]
    pub fn new(context: Context) -> Self {
        Self {
            context,
            ..Self::default()
        }
    }

    /// The parked session as JSON bytes, for the caller to keep in R2, Postgres or anywhere.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// A parked session from [`Parked::to_bytes`].
    ///
    /// # Errors
    /// Returns a `usage` error if the bytes are not a parked session.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        serde_json::from_slice(bytes)
            .map_err(|error| Failure::new(Code::Usage, format!("not a parked session: {error}")))
    }
}
