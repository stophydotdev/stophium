//! Chromium patch rules: `series` lists every patch exactly once, and no patch creates a file.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::Problems;

const PATCHES: &str = "chromium/patches/";

pub(crate) fn check(files: &[String]) -> Problems {
    let on_disk: BTreeSet<&str> = files
        .iter()
        .filter_map(|path| path.strip_prefix(PATCHES))
        .filter(|patch| {
            Path::new(patch)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("patch"))
        })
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
    problems.extend(
        on_disk
            .iter()
            .filter(|patch| !listed.contains(*patch))
            .map(|patch| format!("{PATCHES}{patch} is missing from series")),
    );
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

    use super::{creates_file, series_problems};

    #[test]
    fn series_must_match_the_patches_on_disk() {
        let on_disk = BTreeSet::from(["a.patch", "b.patch"]);
        assert_eq!(
            series_problems("a.patch\nb.patch\n", &on_disk),
            Vec::<String>::new()
        );
        let problems = series_problems("a.patch\na.patch\nc.patch\n", &on_disk);
        assert_eq!(problems.len(), 3);
        assert!(problems.iter().any(|problem| problem.contains("twice")));
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("c.patch, which does not exist"))
        );
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("b.patch is missing"))
        );
    }

    #[test]
    fn a_patch_that_adds_a_file_is_caught() {
        assert!(creates_file(
            "diff --git a/x b/x\nnew file mode 100644\n--- /dev/null\n+++ b/x\n"
        ));
        assert!(!creates_file(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n"
        ));
    }
}
