//! Checks that no lint expresses: file size, the `AGENTS.md` budget, plain comments, and the
//! Chromium patch rules: `series` lists every patch exactly once, and no patch creates a file.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;

use crate::{GENERATED, Problems, has_extension};

const MAX_TOKENS: usize = 3_000;
const AGENTS_MAX_TOKENS: usize = 1_000;
const BYTES_PER_TOKEN: usize = 4;
const PATCHES: &str = "chromium/patches/";

/// Files imported from Stophy's Chromium fork that are over the size limit.
/// Split each one once a build can verify the change, then delete its line: a line for a file
/// that is back under the limit, or gone, fails the check.
const SIZE_EXCEPTIONS: &[&str] = &[
    "chromium/checks/gpu_check.py",
    "chromium/checks/gpu_probe.js",
    "chromium/checks/input_check.py",
    "chromium/devices/capture.js",
    "chromium/src/fonts/config.cc",
    "chromium/src/fonts/families.cc",
    "chromium/src/persona/parse.cc",
    "chromium/src/persona/persona_unittest.cc",
];

pub(crate) fn check() -> Problems {
    let listed = match crate::output(
        "git",
        "ls-files -z --cached --others --exclude-standard",
        &[],
    ) {
        Ok(listed) => listed,
        Err(problem) => return vec![problem],
    };
    let files: Vec<&str> = listed.split('\0').filter(|path| !path.is_empty()).collect();
    let mut problems: Problems = files
        .iter()
        .filter(|path| !GENERATED.contains(path))
        .flat_map(|path| check_file(path))
        .collect();
    problems.extend(SIZE_EXCEPTIONS.iter().filter_map(|exception| {
        let bytes = fs::metadata(exception).map_or(0, |metadata| metadata.len());
        let oversized = usize::try_from(bytes).map_or(true, |bytes| tokens(bytes) > MAX_TOKENS);
        (!(files.contains(exception) && oversized)).then(|| {
            format!("{exception}: no longer over the size limit. Remove it from SIZE_EXCEPTIONS.")
        })
    }));
    problems.extend(patch_problems(&files));
    problems
}

fn tokens(bytes: usize) -> usize {
    bytes / BYTES_PER_TOKEN
}

fn check_file(path: &str) -> Problems {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(error) => return vec![format!("{path}: {error}")],
    };
    let mut problems: Problems = oversized(path, bytes.len()).into_iter().collect();
    if has_extension(path, "rs") {
        problems.extend(plain_comments(path, &String::from_utf8_lossy(&bytes)));
    }
    problems
}

fn oversized(path: &str, bytes: usize) -> Option<String> {
    let tokens = tokens(bytes);
    if SIZE_EXCEPTIONS.contains(&path) {
        None
    } else if path == "AGENTS.md" {
        (tokens > AGENTS_MAX_TOKENS).then(|| format!(
            "{path}: {tokens} tokens, over {AGENTS_MAX_TOKENS}. Every agent loads it on every turn: move detail into a doc it points to."
        ))
    } else {
        (tokens > MAX_TOKENS).then(|| format!(
            "{path}: {tokens} tokens, over {MAX_TOKENS}. Split it into files named for each job."
        ))
    }
}

fn plain_comments(path: &str, source: &str) -> Problems {
    let plain = |line: &str| {
        let line = line.trim_start();
        let doc = ["///", "//!", "/**", "/*!"]
            .iter()
            .any(|doc| line.starts_with(doc));
        (line.starts_with("//") || line.starts_with("/*")) && !doc
    };
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| plain(line))
        .map(|(index, _)| format!(
            "{path}:{}: plain comment. Name the code so it explains itself, or write /// docs on a public item.",
            index + 1
        ))
        .collect()
}

fn patch_problems(files: &[&str]) -> Problems {
    let on_disk: BTreeSet<&str> = files
        .iter()
        .filter_map(|path| path.strip_prefix(PATCHES))
        .filter(|patch| has_extension(patch, "patch"))
        .collect();
    let series = match fs::read_to_string(format!("{PATCHES}series")) {
        Ok(series) => series,
        Err(_) if on_disk.is_empty() => return Vec::new(),
        Err(error) => return vec![format!("{PATCHES}series: {error}")],
    };
    let mut problems = series_problems(&series, &on_disk);
    for patch in &on_disk {
        match fs::read_to_string(format!("{PATCHES}{patch}")) {
            Ok(text) if creates_file(&text) => problems.push(format!(
                "{PATCHES}{patch} creates a file. New files belong in chromium/src/, which build.sh copies into the tree as //stophium."
            )),
            Ok(_) => {}
            Err(error) => problems.push(format!("{PATCHES}{patch}: {error}")),
        }
    }
    problems
}

fn series_problems(series: &str, on_disk: &BTreeSet<&str>) -> Problems {
    let mut listed = BTreeSet::new();
    let mut problems = Vec::new();
    for patch in series
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if !listed.insert(patch) {
            problems.push(format!("{PATCHES}series lists {patch} twice"));
        }
        if !on_disk.contains(patch) {
            problems.push(format!(
                "{PATCHES}series lists {patch}, which does not exist"
            ));
        }
    }
    let unlisted = on_disk.difference(&listed);
    problems.extend(unlisted.map(|patch| format!("{PATCHES}{patch} is missing from series")));
    problems
}

fn creates_file(patch: &str) -> bool {
    patch
        .lines()
        .any(|line| line.starts_with("new file mode") || line == "--- /dev/null")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Problems, creates_file, oversized, plain_comments, series_problems};

    #[test]
    fn plain_comments_fail_on_their_line_and_docs_pass() {
        let source = "/// Launches.\n//! The crate.\nlet url = \"https://a.b\";\n    // why\n/* off */\n/** doc */\n";
        let problems = plain_comments("a.rs", source);
        assert_eq!(problems.len(), 2);
        assert!(problems[0].starts_with("a.rs:4: plain comment"));
        assert!(problems[1].starts_with("a.rs:5: plain comment"));
    }

    #[test]
    fn files_stay_under_three_thousand_tokens_and_agents_md_under_one_thousand() {
        assert!(oversized("a.rs", 12_000).is_none());
        assert!(oversized("a.rs", 12_004).is_some());
        assert!(oversized("AGENTS.md", 4_000).is_none());
        assert!(oversized("AGENTS.md", 4_004).is_some());
        assert!(oversized("chromium/src/fonts/config.cc", 99_999).is_none());
    }

    #[test]
    fn series_must_list_each_patch_on_disk_once() {
        let on_disk = BTreeSet::from(["a.patch", "b.patch"]);
        assert_eq!(
            series_problems("a.patch\nb.patch\n", &on_disk),
            Problems::new()
        );
        assert_eq!(
            series_problems("a.patch\na.patch\nc.patch\n", &on_disk),
            [
                "chromium/patches/series lists a.patch twice",
                "chromium/patches/series lists c.patch, which does not exist",
                "chromium/patches/b.patch is missing from series",
            ]
        );
    }

    #[test]
    fn a_patch_that_adds_a_file_is_caught() {
        assert!(creates_file(
            "diff --git a/x b/x\nnew file mode 100644\n--- /dev/null\n"
        ));
        assert!(!creates_file(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n"
        ));
    }
}
