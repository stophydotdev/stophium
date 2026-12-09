//! State files on disk: plain JSON, or sealed when a key is available, and readable by their
//! owner only either way.

use std::fs;
use std::path::Path;

use serde_json::json;

use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::sealed::{self, Key};
use crate::state::State;

/// Authenticated with every sealed state file, so no other sealed file opens as one.
const PURPOSE: &str = "stophium state";

/// Reads a state file, sealed or plain. The key is looked up only for a sealed file.
pub(crate) fn read(path: &Path) -> Result<State> {
    let bytes = fs::read(path)
        .map_err(|error| Failure::new(Code::Io, format!("{}: {error}", path.display())))?;
    let key = if sealed::is_sealed(&bytes) {
        sealed::key()?
    } else {
        None
    };
    decode(bytes, key.as_ref()).map_err(|failure| {
        Failure::new(
            failure.code,
            format!("{}: {}", path.display(), failure.message),
        )
    })
}

pub(crate) fn decode(bytes: Vec<u8>, key: Option<&Key>) -> Result<State> {
    let plain = sealed::unseal(key, PURPOSE, bytes)?;
    serde_json::from_slice(&plain).map_err(|error| {
        let at = format!("line {}, column {}", error.line(), error.column());
        Failure::new(Code::Usage, format!("not a state file ({at})"))
    })
}

pub(crate) fn write(path: &Path, state: &State, key: Option<&Key>) -> Result<()> {
    let json =
        serde_json::to_vec(state).map_err(|error| Failure::new(Code::Io, error.to_string()))?;
    let bytes = match key {
        Some(key) => sealed::seal(key, PURPOSE, &json)?,
        None => json,
    };
    sealed::write_private(path, &bytes)
}

/// Writes the state, sealed when a key is available, and describes what it wrote.
pub(crate) fn save(path: &Path, state: &State) -> Result<Output> {
    let key = sealed::key()?;
    write(path, state, key.as_ref())?;
    let origins: Vec<&str> = state
        .origins
        .iter()
        .map(|origin| origin.origin.as_str())
        .collect();
    let how = if key.is_some() {
        "encrypted"
    } else {
        "not encrypted: set STOPHIUM_KEY to encrypt state files"
    };
    Ok(Output {
        text: format!(
            "saved {} cookies and localStorage for {} origins to {} ({how})",
            state.cookies.len(),
            origins.len(),
            path.display()
        ),
        json: json!({
            "path": path,
            "cookies": state.cookies.len(),
            "origins": origins,
            "encrypted": key.is_some(),
        }),
    })
}
