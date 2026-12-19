use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{FileType, Mode, OFlags, fchmod, fstat, open};
use rustix::process::geteuid;

use crate::failure::{Failure, Result};

/// Makes `dir` if it is missing and keeps it private to this user. A folder that is already
/// there is opened without following a link, refused unless it is a real folder this user
/// owns, and tightened to 0700 when others could read it.
pub(super) fn dir(dir: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|error| Failure::io(dir, error))?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = open(dir, flags, Mode::empty()).map_err(|error| Failure::io(dir, error))?;
    let stat = fstat(&fd).map_err(|error| Failure::io(dir, error))?;
    let folder = FileType::from_raw_mode(stat.st_mode) == FileType::Directory;
    if !folder || stat.st_uid != geteuid().as_raw() {
        let message = "not a folder owned by this user";
        return Err(Failure::io(dir, message));
    }
    if Mode::from_raw_mode(stat.st_mode).intersects(Mode::RWXG | Mode::RWXO) {
        fchmod(&fd, Mode::RWXU).map_err(|error| Failure::io(dir, error))?;
    }
    Ok(())
}

/// A new file beside `path` that only this user can read, under a name no one could have
/// guessed and planted a link at.
pub(super) fn partial(path: &Path) -> Result<(PathBuf, File)> {
    loop {
        let seed = crate::browser::identity::random_seed();
        let partial = path.with_extension(format!("json.{seed:016x}.partial"));
        match create_new(&partial) {
            Ok(file) => return Ok((partial, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(Failure::io(&partial, error)),
        }
    }
}

fn create_new(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::ErrorKind;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::{create_new, dir};

    fn scratch() -> std::path::PathBuf {
        let seed = crate::browser::identity::random_seed();
        let root = std::env::temp_dir().join(format!("stophium-private-{seed:016x}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn a_folder_others_could_read_is_tightened_to_its_owner() {
        let root = scratch();
        let loose = root.join("loose");
        fs::create_dir(&loose).unwrap();
        fs::set_permissions(&loose, fs::Permissions::from_mode(0o755)).unwrap();
        dir(&loose).unwrap();
        let mode = fs::metadata(&loose).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_link_planted_where_a_folder_goes_is_refused() {
        let root = scratch();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let planted = root.join("planted");
        symlink(&target, &planted).unwrap();
        assert!(dir(&planted).is_err());
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_link_planted_where_the_partial_file_goes_is_not_followed() {
        let root = scratch();
        let target = root.join("target");
        fs::write(&target, "theirs").unwrap();
        let planted = root.join("x.json.partial");
        symlink(&target, &planted).unwrap();
        let error = create_new(&planted).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&target).unwrap(), "theirs");
        fs::remove_dir_all(root).unwrap();
    }
}
