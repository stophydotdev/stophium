//! State files on disk: plain JSON, or sealed when a key is available, and readable by their
//! owner only either way.

use std::path::Path;

use serde_json::json;

use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::sealed::{self, Key};
use crate::state::State;

/// Authenticated with every sealed state file, so no other sealed file opens as one.
const PURPOSE: &str = "stophium state";

/// Reads a state file, sealed or plain. `key` is asked for only when the file is sealed.
pub(crate) fn read(path: &Path, key: impl FnOnce() -> Result<Option<Key>>) -> Result<State> {
    let bytes = std::fs::read(path).map_err(|error| Failure::io(path, error))?;
    let key = sealed::is_sealed(&bytes).then(key).transpose()?.flatten();
    let state = sealed::unseal(key.as_ref(), PURPOSE, bytes).and_then(|plain| {
        serde_json::from_slice(&plain).map_err(|error| {
            let at = format!("line {}, column {}", error.line(), error.column());
            Failure::new(Code::Usage, format!("not a state file ({at})"))
        })
    });
    let at_path = |failure: Failure| format!("{}: {}", path.display(), failure.message);
    state.map_err(|failure| Failure::new(failure.code, at_path(failure)))
}

/// Writes the state, sealed with `key` when there is one, and describes what it wrote.
pub(crate) fn save(path: &Path, state: &State, key: Option<&Key>) -> Result<Output> {
    let plain = serde_json::to_vec(state).map_err(|error| Failure::io(path, error))?;
    let bytes = match key {
        Some(key) => sealed::seal(key, PURPOSE, &plain)?,
        None => plain,
    };
    sealed::write_private(path, &bytes)?;
    let origins: Vec<&str> = state
        .origins
        .iter()
        .map(|saved| saved.origin.as_str())
        .collect();
    let how = key.map_or(
        "not encrypted: set STOPHIUM_KEY to encrypt state files",
        |_| "encrypted",
    );
    let (cookies, count, shown) = (state.cookies.len(), origins.len(), path.display());
    let text =
        format!("saved {cookies} cookies and localStorage for {count} origins to {shown} ({how})");
    let json =
        json!({"path": path, "cookies": cookies, "origins": origins, "encrypted": key.is_some()});
    Ok(Output { text, json })
}
