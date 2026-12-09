//! The compiled engine files in the cache. Each kind of request keeps one file, and a change to
//! its lists makes a new file that replaces it the first time it is needed.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};

use crate::block::ADBLOCK_VERSION;
use crate::failure::Result;
use crate::lists::write_atomically;

/// What an engine is compiled from.
pub(crate) struct Sources {
    /// Each filter list, by name, with its text.
    pub(crate) lists: Vec<(&'static str, String)>,
    /// One rule per line: resource types, `--rules` and `--rules-file`.
    pub(crate) rules: Option<String>,
}

/// The engine file for `sources` in the cache under `root`, compiled first when it is not there.
///
/// The file is named by a hash of the crate version, the rules and the names of the lists, then
/// a hash of the lists' text. Unchanged lists reuse the file, and `stophium lists update` leaves
/// it alone. Changed lists make a new file, which removes the older files of the same first part;
/// one that cannot be removed only costs disk space. With `rule_text` the engine can say which
/// rule matched, at the cost of a larger file.
pub(crate) fn compiled(root: &Path, sources: Sources, rule_text: bool) -> Result<PathBuf> {
    let (mut kind, mut content) = (DefaultHasher::new(), DefaultHasher::new());
    let names: Vec<_> = sources.lists.iter().map(|(name, _)| name).collect();
    (ADBLOCK_VERSION, rule_text, names, &sources.rules).hash(&mut kind);
    let texts: Vec<String> = sources.lists.into_iter().map(|(_, text)| text).collect();
    Hash::hash_slice(&texts, &mut content);
    let dir = root.join("engines");
    let prefix = format!("{:016x}-", kind.finish());
    let path = dir.join(format!("{prefix}{:016x}.dat", content.finish()));
    if path.exists() {
        return Ok(path);
    }
    let mut set = FilterSet::new(rule_text);
    for text in texts.into_iter().chain(sources.rules) {
        set.add_filter_list(text, ParseOptions::default());
    }
    write_atomically(&path, &Engine::new_with_filter_set(set).serialize())?;
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let replaced = entry.file_name().to_string_lossy().starts_with(&prefix);
        if replaced && entry.path() != path {
            fs::remove_file(entry.path()).ok();
        }
    }
    Ok(path)
}
