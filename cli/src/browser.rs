//! Which browser to start: `--chrome` or `STOPHIUM_CHROME` when given, else the build
//! `stophium install` put in the cache.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The stophium Chromium build this CLI needs: the Chromium tag in `chromium/VERSION`, so a
/// CLI always runs the browser built from its own commit. `stophium install` downloads it
/// from the release `chromium-<VERSION>`.
pub(crate) const VERSION: &str = include_str!("../../chromium/VERSION").trim_ascii();

/// The browser executable inside an unpacked build.
pub(crate) const EXECUTABLE: &str = if cfg!(target_os = "macos") {
    "Chromium.app/Contents/MacOS/Chromium"
} else if cfg!(windows) {
    "chrome.exe"
} else {
    "chrome"
};

/// The browser to start: the one given, or else the installed build.
pub(crate) fn chrome(given: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(given) = given {
        return Ok(given.to_owned());
    }
    let installed = install_dir()?.join(EXECUTABLE);
    if installed.is_file() {
        Ok(installed)
    } else {
        Err(format!(
            "no browser at {}: run `stophium install`, or set STOPHIUM_CHROME",
            installed.display()
        ))
    }
}

/// Where `stophium install` puts this CLI's browser.
pub(crate) fn install_dir() -> Result<PathBuf, String> {
    let home = stophium_home(
        env::var_os("STOPHIUM_HOME"),
        env::var_os("XDG_CACHE_HOME"),
        env::home_dir(),
    )
    .ok_or("no home folder to install into: set STOPHIUM_HOME")?;
    Ok(home.join("browser").join(VERSION))
}

/// This machine's name in release asset names, such as `linux-x64`.
pub(crate) fn platform() -> Result<&'static str, String> {
    let (os, arch) = (env::consts::OS, env::consts::ARCH);
    platform_of(os, arch).ok_or_else(|| format!("no stophium browser is built for {os} {arch}"))
}

/// `STOPHIUM_HOME`, else `stophium` in `XDG_CACHE_HOME`, else `~/.cache/stophium`. The XDG
/// spec says to ignore a relative `XDG_CACHE_HOME`.
fn stophium_home(
    stophium_home: Option<OsString>,
    xdg_cache_home: Option<OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let set = |value: Option<OsString>| value.filter(|value| !value.is_empty()).map(PathBuf::from);
    set(stophium_home)
        .or_else(|| {
            set(xdg_cache_home)
                .filter(|cache| cache.is_absolute())
                .map(|cache| cache.join("stophium"))
        })
        .or_else(|| home.map(|home| home.join(".cache").join("stophium")))
}

fn platform_of(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("macos", "aarch64") => Some("macos-arm64"),
        ("windows", "x86_64") => Some("windows-x64"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use super::{chrome, platform_of, stophium_home};

    #[test]
    fn stophium_home_wins_then_xdg_cache_then_home() {
        let home = || Some(PathBuf::from("/home/u"));
        let os = |value: &str| Some(OsString::from(value));
        assert_eq!(
            stophium_home(os("/opt/stophium"), os("/xdg"), home()),
            Some(PathBuf::from("/opt/stophium"))
        );
        assert_eq!(
            stophium_home(None, os("/xdg"), home()),
            Some(PathBuf::from("/xdg/stophium"))
        );
        assert_eq!(
            stophium_home(os(""), os("relative"), home()),
            Some(PathBuf::from("/home/u/.cache/stophium"))
        );
        assert_eq!(stophium_home(None, None, None), None);
    }

    #[test]
    fn release_platforms_match_rust_targets() {
        assert_eq!(platform_of("linux", "x86_64"), Some("linux-x64"));
        assert_eq!(platform_of("linux", "aarch64"), Some("linux-arm64"));
        assert_eq!(platform_of("macos", "aarch64"), Some("macos-arm64"));
        assert_eq!(platform_of("windows", "x86_64"), Some("windows-x64"));
        assert_eq!(platform_of("macos", "x86_64"), None);
    }

    #[test]
    fn a_given_browser_is_used_as_is() {
        assert_eq!(
            chrome(Some(Path::new("/opt/stophium/chrome"))),
            Ok(PathBuf::from("/opt/stophium/chrome"))
        );
    }
}
