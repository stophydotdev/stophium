//! Which browser to start: `--chrome` or `STOPHIUM_CHROME` when given, else the build
//! `stophium install` put in the cache.

use std::env;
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
    let home = crate::home::cache()
        .map_err(|failure| format!("no home folder to install into: {}", failure.message))?;
    Ok(home.join("browser").join(VERSION))
}

/// This machine's name in release asset names, such as `linux-x64`.
pub(crate) fn platform() -> Result<&'static str, String> {
    let (os, arch) = (env::consts::OS, env::consts::ARCH);
    platform_of(os, arch).ok_or_else(|| format!("no stophium browser is built for {os} {arch}"))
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
    use std::path::{Path, PathBuf};

    use super::{chrome, platform_of};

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
