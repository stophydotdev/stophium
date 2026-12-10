//! Where stophium keeps its files between runs.

use std::env;
use std::path::{Path, PathBuf};

use crate::failure::{Code, Failure, Result};

/// `STOPHIUM_HOME`, else `stophium` in `XDG_CACHE_HOME`, else `~/.cache/stophium`: sessions,
/// filter lists and engines, proxy exits, devices, the shared HTTP cache and the installed
/// browser each keep a folder inside it.
pub(crate) fn cache() -> Result<PathBuf> {
    folder("XDG_CACHE_HOME", ".cache")
}

/// `STOPHIUM_HOME`, else `stophium` in `XDG_DATA_HOME`, else `~/.local/share/stophium`. Saved
/// logins are data, not cache, so they live here, apart from sessions.
pub(crate) fn data() -> Result<PathBuf> {
    folder("XDG_DATA_HOME", ".local/share")
}

fn folder(xdg: &str, under_home: &str) -> Result<PathBuf> {
    let var = |name| env::var_os(name).filter(|value| !value.is_empty());
    let stophium = var("STOPHIUM_HOME").map(PathBuf::from);
    let xdg = var(xdg).map(PathBuf::from);
    choose(stophium, xdg, env::home_dir(), Path::new(under_home))
        .ok_or_else(|| Failure::new(Code::Io, "set HOME or STOPHIUM_HOME"))
}

/// The XDG spec says to ignore a relative XDG folder.
fn choose(
    stophium: Option<PathBuf>,
    xdg: Option<PathBuf>,
    home: Option<PathBuf>,
    under_home: &Path,
) -> Option<PathBuf> {
    let xdg = xdg.filter(|folder| folder.is_absolute());
    stophium
        .or_else(|| xdg.map(|folder| folder.join("stophium")))
        .or_else(|| home.map(|home| home.join(under_home).join("stophium")))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::choose;

    #[test]
    fn stophium_home_wins_then_xdg_cache_then_home() {
        let home = || Some(PathBuf::from("/home/u"));
        let path = |value: &str| Some(PathBuf::from(value));
        let cache = Path::new(".cache");
        assert_eq!(
            choose(path("/opt/stophium"), path("/xdg"), home(), cache),
            path("/opt/stophium")
        );
        assert_eq!(
            choose(None, path("/xdg"), home(), cache),
            path("/xdg/stophium")
        );
        assert_eq!(
            choose(None, path("relative"), home(), cache),
            path("/home/u/.cache/stophium")
        );
        assert_eq!(
            choose(None, None, home(), Path::new(".local/share")),
            path("/home/u/.local/share/stophium")
        );
        assert_eq!(choose(None, None, None, cache), None);
    }
}
