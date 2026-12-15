//! What a session keeps of the files a page downloads: the limits a download must stay under,
//! the name it is saved as, and the move that makes it visible.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The most bytes one downloaded file may hold.
pub const FILE_BYTES: u64 = 100 * 1024 * 1024;
/// The most bytes a session keeps in all.
pub const TOTAL_BYTES: u64 = 500 * 1024 * 1024;
/// The most files a session keeps.
pub const MOST_FILES: usize = 200;
const NAME_CHARS: usize = 120;

/// A file in a downloads folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// Its name in the folder.
    pub name: String,
    /// Its size in bytes.
    pub size: u64,
}

struct Download {
    name: String,
    bytes: u64,
    refused: bool,
}

/// Which downloads a session may take, from what Chromium reports: how many files it has
/// kept, how many bytes, and what each running download holds so far.
#[derive(Default)]
pub struct Budget {
    saved_bytes: u64,
    saved_files: usize,
    active: HashMap<String, Download>,
}

impl Budget {
    /// A budget that already holds `saved_files` files of `saved_bytes` bytes in all.
    #[must_use]
    pub fn new(saved_bytes: u64, saved_files: usize) -> Self {
        Self {
            saved_bytes,
            saved_files,
            active: HashMap::new(),
        }
    }

    /// Takes note that the download `guid` began as `name`; true when it must be cancelled
    /// because the session holds as many files as it may.
    pub fn begin(&mut self, guid: &str, name: &str) -> bool {
        let live = self
            .active
            .values()
            .filter(|download| !download.refused)
            .count();
        let refused = self.saved_files + live >= MOST_FILES;
        let download = Download {
            name: name.to_owned(),
            bytes: 0,
            refused,
        };
        self.active.insert(guid.to_owned(), download);
        refused
    }

    /// Takes note that the download `guid` holds `bytes`; true when it must be cancelled
    /// because it, or it with the others, holds more than a file or the session may.
    pub fn grow(&mut self, guid: &str, bytes: u64) -> bool {
        let others: u64 = self
            .active
            .iter()
            .filter(|(other, download)| other.as_str() != guid && !download.refused)
            .map(|(_, download)| download.bytes)
            .sum();
        let over = bytes > FILE_BYTES
            || self
                .saved_bytes
                .saturating_add(others)
                .saturating_add(bytes)
                > TOTAL_BYTES;
        let Some(download) = self.active.get_mut(guid) else {
            return true;
        };
        if download.refused {
            return false;
        }
        if over {
            download.refused = true;
            download.bytes = 0;
        } else {
            download.bytes = bytes;
        }
        over
    }

    /// Takes note that the download `guid` ended. When it `completed` and was not refused, the
    /// session keeps it, and this returns the name its page suggested.
    pub fn finish(&mut self, guid: &str, completed: bool) -> Option<String> {
        let download = self.active.remove(guid)?;
        if !completed || download.refused {
            return None;
        }
        self.saved_bytes += download.bytes;
        self.saved_files += 1;
        Some(download.name)
    }
}

/// Whether `text` is a download's guid, as Chromium writes it: safe to use as a file name.
#[must_use]
pub fn is_guid(text: &str) -> bool {
    text.len() == 36
        && text.char_indices().all(|(at, ch)| {
            if matches!(at, 8 | 13 | 18 | 23) {
                ch == '-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
}

/// A file name for what a page suggested: no folders, only letters, digits and `_ . - space`,
/// no leading dot, at most 120 characters, and not one in `taken`: a copy is numbered.
#[must_use]
pub fn safe_name(suggested: &str, taken: &BTreeSet<String>) -> String {
    let base = suggested.rsplit('/').next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | ' ') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.');
    let skipped = cleaned.len().saturating_sub(NAME_CHARS);
    let name: String = cleaned.chars().skip(skipped).collect();
    let name = if name.is_empty() { "download" } else { &name };
    if !taken.contains(name) {
        return name.to_owned();
    }
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    (2..=usize::MAX)
        .map(|copy| format!("{stem} ({copy}){extension}"))
        .find(|candidate| !taken.contains(candidate))
        .unwrap_or_default()
}

/// The files in `dir` by name; none when it does not exist.
///
/// # Errors
///
/// When `dir` cannot be read.
pub fn list(dir: &Path) -> io::Result<Vec<Saved>> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let size = entry.metadata()?.len();
        files.push(Saved { name, size });
    }
    files.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(files)
}

/// Moves the downloaded file `source` into `saved` under a safe name for `suggested`, and
/// returns its size. A file that is not `done`, is not a plain file, or would take `saved` past
/// the limits is deleted instead, and this returns `None`.
///
/// # Errors
///
/// When `saved` cannot be read or made, or the file cannot be moved or deleted.
pub fn publish(
    saved: &Path,
    source: &Path,
    suggested: &str,
    done: bool,
) -> io::Result<Option<u64>> {
    fs::create_dir_all(saved)?;
    let (plain, size) =
        fs::symlink_metadata(source).map_or((false, u64::MAX), |meta| (meta.is_file(), meta.len()));
    let existing = list(saved)?;
    let used: u64 = existing.iter().map(|file| file.size).sum();
    if !done
        || !plain
        || existing.len() >= MOST_FILES
        || size > FILE_BYTES.min(TOTAL_BYTES.saturating_sub(used))
    {
        return match fs::remove_file(source) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(None),
        };
    }
    let taken = existing.into_iter().map(|file| file.name).collect();
    fs::rename(source, saved.join(safe_name(suggested, &taken)))?;
    Ok(Some(size))
}

/// Moves `source` into `dir` under its own name, made safe and numbered when `dir` has a file
/// of that name, and returns where it went. It is copied when a rename cannot cross to `dir`.
///
/// # Errors
///
/// When `dir` cannot be read or the file cannot be moved.
pub fn place(source: &Path, dir: &Path) -> io::Result<PathBuf> {
    let taken = list(dir)?.into_iter().map(|file| file.name).collect();
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    let target = dir.join(safe_name(&name, &taken));
    if fs::rename(source, &target).is_err() {
        fs::copy(source, &target)?;
        fs::remove_file(source)?;
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::PathBuf;

    use super::{
        Budget, FILE_BYTES, MOST_FILES, TOTAL_BYTES, is_guid, list, place, publish, safe_name,
    };

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("stophium-core-{name}-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_are_cleaned_and_copies_numbered() {
        let taken: BTreeSet<String> = ["report.pdf", "report (2).pdf"].map(String::from).into();
        assert_eq!(safe_name("dir/report.pdf", &taken), "report (3).pdf");
        assert_eq!(safe_name("..hidden", &taken), "hidden");
        assert_eq!(safe_name("", &taken), "download");
        assert_eq!(safe_name("..\\..\\evil", &taken), "_.._evil");
        assert_eq!(safe_name("ré sumé?.txt", &taken), "r_ sum__.txt");
        assert_eq!(safe_name(&"a".repeat(130), &taken).len(), 120);
    }

    #[test]
    fn only_guids_name_files() {
        assert!(is_guid("0b3f6c1e-8d2a-4f5b-9c7e-1a2b3c4d5e6f"));
        assert!(!is_guid("../../etc/passwd"));
        assert!(!is_guid("0b3f6c1e-8d2a-4f5b-9c7e-1a2b3c4d5e6f.crdownload"));
    }

    #[test]
    fn a_file_over_the_limit_is_cancelled_and_the_rest_are_kept() {
        let mut budget = Budget::new(0, 0);
        assert!(!budget.begin("a", "a.bin"));
        assert!(!budget.grow("a", FILE_BYTES));
        assert!(budget.grow("a", FILE_BYTES + 1));
        assert!(
            !budget.grow("a", FILE_BYTES + 2),
            "cancelled once is enough"
        );
        assert_eq!(budget.finish("a", true), None);
        assert!(budget.grow("unknown", 1));
    }

    #[test]
    fn downloads_together_stay_under_the_total() {
        let mut budget = Budget::new(0, 0);
        let each = 90 * 1024 * 1024;
        let guids = ["a", "b", "c", "d", "e", "f"];
        for guid in guids {
            budget.begin(guid, guid);
        }
        assert!(guids[..5].iter().all(|guid| !budget.grow(guid, each)));
        assert!(budget.grow("f", each), "{each} more passes {TOTAL_BYTES}");
        assert_eq!(budget.finish("a", true).as_deref(), Some("a"));
        let mut kept = Budget::new(TOTAL_BYTES, 1);
        kept.begin("g", "g");
        assert!(kept.grow("g", 1), "the bytes already kept count");
    }

    #[test]
    fn a_session_keeps_at_most_so_many_files() {
        let mut budget = Budget::new(0, MOST_FILES - 1);
        assert!(!budget.begin("a", "a"));
        assert!(
            budget.begin("b", "b"),
            "one running, one kept short of the limit"
        );
        assert_eq!(budget.finish("b", true), None);
        assert_eq!(budget.finish("a", true).as_deref(), Some("a"));
        assert!(budget.begin("c", "c"));
        let mut cancelled = Budget::new(0, 0);
        cancelled.begin("a", "a");
        assert_eq!(cancelled.finish("a", false), None);
    }

    #[test]
    fn a_finished_file_is_renamed_safely_and_the_rest_are_deleted() {
        let dir = folder("publish");
        let saved = dir.join("saved");
        let source = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let first = publish(&saved, &source("one", b"abc"), "../r.txt", true).unwrap();
        let second = publish(&saved, &source("two", b"de"), "r.txt", true).unwrap();
        assert_eq!((first, second), (Some(3), Some(2)));
        let unfinished = source("three", b"f");
        assert_eq!(publish(&saved, &unfinished, "r.txt", false).unwrap(), None);
        assert!(!unfinished.exists());
        let names: Vec<String> = list(&saved).unwrap().into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["r (2).txt", "r.txt"]);
        assert_eq!(fs::read(saved.join("r.txt")).unwrap(), b"abc");
        let out = folder("place");
        fs::write(out.join("r.txt"), "mine").unwrap();
        let placed = place(&saved.join("r.txt"), &out).unwrap();
        assert_eq!(placed, out.join("r (2).txt"));
        assert_eq!(fs::read(placed).unwrap(), b"abc");
        assert_eq!(fs::read(out.join("r.txt")).unwrap(), b"mine");
        fs::remove_dir_all(dir).ok();
        fs::remove_dir_all(out).ok();
    }
}
