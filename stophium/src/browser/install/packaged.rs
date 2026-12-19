//! A browser a `.deb`, an `.rpm` or `install.sh` put on the machine.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use super::{EXECUTABLE, VERSION};

/// The command the `.deb`, the `.rpm` and `install.sh` put on `PATH`, a link to the browser
/// they unpack into `/opt/stophium/<VERSION>/`.
const PACKAGED: &str = "stophium-chrome";

/// The packaged browser of this `VERSION`, if `PATH` has one.
pub(super) fn packaged() -> Option<PathBuf> {
    on(&std::env::var_os("PATH").unwrap_or_default())
}

/// The `stophium-chrome` on `path` whose link resolves into a folder named for this `VERSION`.
fn on(path: &OsStr) -> Option<PathBuf> {
    let unpacked = Path::new(VERSION).join(EXECUTABLE);
    std::env::split_paths(path).find_map(|dir| {
        let chrome = fs::canonicalize(dir.join(PACKAGED)).ok()?;
        (chrome.ends_with(&unpacked) && chrome.is_file()).then_some(chrome)
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;

    use super::{EXECUTABLE, PACKAGED, VERSION, on};

    #[test]
    fn a_packaged_stophium_chrome_counts_only_when_it_links_to_this_version() {
        use std::os::unix::fs::symlink;
        let seed = crate::browser::identity::random_seed();
        let root = std::env::temp_dir().join(format!("stophium-packaged-{seed:016x}"));
        let (old, new) = (root.join("bin-old"), root.join("bin-new"));
        for (bin, version) in [(&old, "1.0.0.0"), (&new, VERSION)] {
            let chrome = root.join("opt").join(version).join(EXECUTABLE);
            fs::create_dir_all(chrome.parent().unwrap()).unwrap();
            fs::write(&chrome, b"").unwrap();
            fs::create_dir_all(bin).unwrap();
            symlink(&chrome, bin.join(PACKAGED)).unwrap();
        }
        let path = |dirs: &[&std::path::Path]| std::env::join_paths(dirs).unwrap();
        let wanted = fs::canonicalize(root.join("opt").join(VERSION).join(EXECUTABLE)).unwrap();

        assert_eq!(on(&path(&[&old])), None, "another version is not ours");
        assert_eq!(on(&path(&[&old, &new])), Some(wanted));
        assert_eq!(on(&path(&[&root])), None, "no stophium-chrome on PATH");
        fs::remove_dir_all(root).unwrap();
    }
}
