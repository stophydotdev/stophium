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

impl Sources {
    pub(crate) fn is_empty(&self) -> bool {
        self.lists.is_empty() && self.rules.is_none()
    }
}

/// The engine file for `sources` in the cache under `root`, compiled first when it is not there.
///
/// The file is named by a hash of the crate version, the rules and the names of the lists, then
/// a hash of the lists' text. Unchanged lists reuse the file, and `stophium lists update` leaves
/// it alone. Changed lists make a new file, which removes the older files of the same first part.
/// With `keep_rule_text` the engine can say which rule matched, at the cost of a larger file.
pub(crate) fn compiled(root: &Path, sources: Sources, keep_rule_text: bool) -> Result<PathBuf> {
    let mut kind = DefaultHasher::new();
    let names: Vec<_> = sources.lists.iter().map(|(name, _)| name).collect();
    (ADBLOCK_VERSION, keep_rule_text, names, &sources.rules).hash(&mut kind);
    let mut text = DefaultHasher::new();
    sources
        .lists
        .iter()
        .for_each(|(_, list)| list.hash(&mut text));
    let dir = root.join("engines");
    let prefix = format!("{:016x}-", kind.finish());
    let path = dir.join(format!("{prefix}{:016x}.dat", text.finish()));
    if !path.exists() {
        write_atomically(&path, &compile(sources, keep_rule_text))?;
        forget_replaced(&dir, &prefix, &path);
    }
    Ok(path)
}

/// Files that cannot be removed only cost disk space, so failures are ignored.
fn forget_replaced(dir: &Path, prefix: &str, current: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let replaced = entry.file_name().to_string_lossy().starts_with(prefix);
        if replaced && entry.path() != current {
            fs::remove_file(entry.path()).ok();
        }
    }
}

fn compile(sources: Sources, keep_rule_text: bool) -> Vec<u8> {
    let mut set = FilterSet::new(keep_rule_text);
    let texts = sources.lists.into_iter().map(|(_, text)| text);
    for text in texts.chain(sources.rules) {
        set.add_filter_list(text, ParseOptions::default());
    }
    Engine::new_with_filter_set(set).serialize()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Sources, compiled};
    use crate::block_check::verdict;

    fn sources(list: &str, rules: &str) -> Sources {
        Sources {
            lists: vec![("easylist", list.to_owned())],
            rules: Some(rules.to_owned()),
        }
    }

    fn verdict_of(engine: &Path, url: &str) -> crate::block_check::Verdict {
        let bytes = std::fs::read(engine).unwrap();
        verdict(&bytes, url, "https://site.example/", "script").unwrap()
    }

    fn root() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "stophium-engines-{:016x}",
            crate::identity::random_seed()
        ))
    }

    #[test]
    fn a_changed_list_replaces_its_engine_and_nothing_else_is_touched() {
        let root = root();
        let old = compiled(&root, sources("||ads.example^\n", ""), false).unwrap();
        let rules_only = compiled(&root, sources("", "*$image"), false).unwrap();
        let again = compiled(&root, sources("||ads.example^\n", ""), false).unwrap();
        assert_eq!(again, old);

        let new = compiled(
            &root,
            sources("||ads.example^\n||more.example^\n", ""),
            false,
        )
        .unwrap();
        assert_ne!(new, old);
        assert!(!old.exists(), "the engine it replaces is removed");
        assert!(rules_only.exists(), "an engine without that list stays");
        assert!(verdict_of(&new, "https://more.example/a.js").blocked);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_engine_without_rule_text_is_smaller_and_blocks_the_same_requests() {
        let root = root();
        let list = "||ads.example^\n||tracker.example^$script\n@@||ads.example/ok.js\n";
        let lean = compiled(&root, sources(list, "*$image"), false).unwrap();
        let kept = compiled(&root, sources(list, "*$image"), true).unwrap();
        assert_ne!(lean, kept);
        assert!(std::fs::metadata(&lean).unwrap().len() < std::fs::metadata(&kept).unwrap().len());
        for url in [
            "https://ads.example/a.js",
            "https://ads.example/ok.js",
            "https://tracker.example/t.js",
            "https://site.example/app.js",
        ] {
            assert_eq!(
                verdict_of(&lean, url).blocked,
                verdict_of(&kept, url).blocked,
                "{url}"
            );
        }
        let rule = verdict_of(&kept, "https://ads.example/a.js").filter;
        assert_eq!(rule.as_deref(), Some("||ads.example^"));
        assert_ne!(
            verdict_of(&lean, "https://ads.example/a.js")
                .filter
                .as_deref(),
            rule.as_deref()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
