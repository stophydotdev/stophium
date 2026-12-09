//! Where stophium keeps files between runs.

use std::path::PathBuf;

use crate::failure::{Code, Failure, Result};

/// `STOPHIUM_HOME`, else `XDG_CACHE_HOME/stophium`, else `~/.cache/stophium`. Sessions, filter
/// lists and proxy exit lookups each keep a folder inside it.
pub(crate) fn root() -> Result<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    var("STOPHIUM_HOME")
        .map(PathBuf::from)
        .or_else(|| var("XDG_CACHE_HOME").map(|cache| PathBuf::from(cache).join("stophium")))
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".cache/stophium")))
        .ok_or_else(|| Failure::new(Code::Io, "set HOME or STOPHIUM_HOME"))
}
