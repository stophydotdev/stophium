//! Checks that no lint expresses: file size, the `AGENTS.md` budget, and plain comments.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use crate::Problems;

const MAX_TOKENS: usize = 3_000;
const AGENTS_MAX_TOKENS: usize = 1_000;
const BYTES_PER_TOKEN: usize = 4;
const SKIPPED: &[&str] = &[
    "Cargo.lock",
    "packages/node/package-lock.json",
    "packages/python/uv.lock",
];

/// Files imported from Stophy's Chromium fork that are over the size limit.
/// Split each one once a build can verify the change, then delete its line: a line for a file
/// that is back under the limit, or gone, fails the check.
const SIZE_EXCEPTIONS: &[&str] = &[
    "chromium/checks/fonts_check.py",
    "chromium/src/fonts/config.cc",
    "chromium/src/fonts/families.cc",
    "chromium/checks/gpu_check.py",
    "chromium/checks/gpu_probe.js",
    "chromium/checks/input_check.py",
    "chromium/src/persona/parse.cc",
    "chromium/src/persona/persona_unittest.cc",
    "chromium/personas/capture.js",
];

pub(crate) fn check() -> Result<(), Problems> {
    let files = files().map_err(|problem| vec![problem])?;
    let mut problems: Problems = files
        .iter()
        .filter(|path| !SKIPPED.contains(&path.as_str()))
        .flat_map(|path| check_file(path))
        .collect();
    problems.extend(stale_exceptions(&files));
    problems.extend(crate::chromium::check(&files));
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

fn files() -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .output()
        .map_err(|error| format!("git ls-files: {error}"))?;
    if !output.status.success() {
        return Err("git ls-files failed".to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

fn check_file(path: &str) -> Problems {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(error) => return vec![format!("{path}: {error}")],
    };
    let mut problems: Problems = oversized(path, bytes.len()).into_iter().collect();
    if Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("rs"))
    {
        problems.extend(plain_comments(path, &String::from_utf8_lossy(&bytes)));
    }
    problems
}

fn stale_exceptions(files: &[String]) -> Problems {
    SIZE_EXCEPTIONS
        .iter()
        .filter(|exception| {
            let size = fs::metadata(exception).map(|metadata| metadata.len());
            let still_oversized = files.iter().any(|path| path == *exception)
                && size.is_ok_and(|bytes| {
                    usize::try_from(bytes).is_ok_and(|bytes| bytes / BYTES_PER_TOKEN > MAX_TOKENS)
                });
            !still_oversized
        })
        .map(|exception| {
            format!("{exception}: no longer over the size limit. Remove it from SIZE_EXCEPTIONS.")
        })
        .collect()
}

fn oversized(path: &str, bytes: usize) -> Option<String> {
    if SIZE_EXCEPTIONS.contains(&path) {
        return None;
    }
    let tokens = bytes / BYTES_PER_TOKEN;
    if path == "AGENTS.md" {
        return (tokens > AGENTS_MAX_TOKENS).then(|| {
            format!(
                "{path}: {tokens} tokens, over {AGENTS_MAX_TOKENS}. Every agent loads it on every turn: move detail into a doc it points to."
            )
        });
    }
    (tokens > MAX_TOKENS).then(|| {
        format!(
            "{path}: {tokens} tokens, over {MAX_TOKENS}. Split it into files named for each job."
        )
    })
}

fn plain_comments(path: &str, source: &str) -> Problems {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| is_plain_comment(line))
        .map(|(index, _)| {
            format!(
                "{path}:{}: plain comment. Name the code so it explains itself, or write /// docs on a public item.",
                index + 1
            )
        })
        .collect()
}

fn is_plain_comment(line: &str) -> bool {
    let line = line.trim_start();
    let line_comment =
        line.starts_with("//") && !line.starts_with("///") && !line.starts_with("//!");
    let block_comment =
        line.starts_with("/*") && !line.starts_with("/**") && !line.starts_with("/*!");
    line_comment || block_comment
}

#[cfg(test)]
mod tests {
    use super::{is_plain_comment, oversized, plain_comments};

    #[test]
    fn docs_pass_and_plain_comments_fail() {
        assert!(!is_plain_comment("/// Launches Chromium."));
        assert!(!is_plain_comment("//! The crate."));
        assert!(!is_plain_comment("let url = \"https://example.com\";"));
        assert!(is_plain_comment("    // increment the counter"));
        assert!(is_plain_comment("/* disabled */"));
    }

    #[test]
    fn plain_comments_report_their_line() {
        let problems = plain_comments("a.rs", "fn a() {}\n// why\nfn b() {}\n");
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("a.rs:2:"));
    }

    #[test]
    fn size_limit_is_three_thousand_tokens() {
        assert!(oversized("a.rs", 12_000).is_none());
        assert!(oversized("a.rs", 12_004).is_some());
    }

    #[test]
    fn agents_md_limit_is_one_thousand_tokens() {
        assert!(oversized("AGENTS.md", 4_000).is_none());
        assert!(oversized("AGENTS.md", 4_004).is_some());
    }
}
