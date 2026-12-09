//! Whether a browser can apply `--block`.

use std::fs;
use std::path::Path;

/// Fails unless the browser at `chrome` loads `--stophium-block`: stophium's Chromium keeps
/// `libstophium_block` beside its binary, and any other browser ignores the switch and blocks
/// nothing.
pub(crate) fn can_block(chrome: &Path) -> Result<(), String> {
    let binary = fs::canonicalize(chrome).unwrap_or_else(|_| chrome.to_owned());
    let dir = binary.parent().unwrap_or_else(|| Path::new("."));
    if ["libstophium_block.so", "libstophium_block.dylib"]
        .iter()
        .any(|library| dir.join(library).is_file())
    {
        return Ok(());
    }
    Err(format!(
        "--block needs stophium's Chromium, and {} has no libstophium_block beside it: run \
         `stophium install`, or drop --block",
        chrome.display()
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    #[test]
    fn only_a_browser_with_the_block_library_can_block() {
        let dir = std::env::temp_dir().join(format!("stophium-can-block-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let chrome = dir.join("chrome");
        fs::write(&chrome, "").unwrap();
        let refused = super::can_block(&chrome).unwrap_err();
        assert!(refused.contains("libstophium_block"), "{refused}");
        fs::write(dir.join("libstophium_block.so"), "").unwrap();
        assert_eq!(super::can_block(&chrome), Ok(()));
        fs::remove_dir_all(dir).unwrap();
    }
}
