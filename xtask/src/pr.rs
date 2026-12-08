//! Pull request size: a change small enough to review properly.

use std::path::Path;
use std::process::Command;

use crate::Problems;

const MAX_CHANGED_LINES: usize = 1_500;
const SKIPPED: &[&str] = &[
    "Cargo.lock",
    "LICENSE",
    "packages/node/package-lock.json",
    "packages/python/uv.lock",
];

pub(crate) fn check() -> Result<(), Problems> {
    let pull_request_base = std::env::var("GITHUB_BASE_REF")
        .ok()
        .filter(|base| !base.is_empty());
    let base = pull_request_base.as_deref().unwrap_or("main");
    let range = format!("origin/{base}...HEAD");
    match git_numstat(&range) {
        Ok(numstat) => within_limit(changed_lines(&numstat), base),
        Err(problem) if pull_request_base.is_some() => Err(vec![problem]),
        Err(_) => Ok(()),
    }
}

fn git_numstat(range: &str) -> Result<String, String> {
    let output = Command::new("git")
        .args(["diff", "--numstat", "--find-renames", range])
        .output()
        .map_err(|error| format!("git diff: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "git diff {range} failed. CI needs the full history: actions/checkout with fetch-depth: 0."
        ))
    }
}

fn within_limit(changed: usize, base: &str) -> Result<(), Problems> {
    if changed > MAX_CHANGED_LINES {
        Err(vec![format!(
            "{changed} changed lines against {base}, over {MAX_CHANGED_LINES}. Split it into pull requests that each solve one problem."
        )])
    } else {
        Ok(())
    }
}

fn changed_lines(numstat: &str) -> usize {
    numstat
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let added = fields.next()?.parse::<usize>().ok()?;
            let deleted = fields.next()?.parse::<usize>().ok()?;
            counted(fields.next()?).then_some(added + deleted)
        })
        .sum()
}

fn counted(path: &str) -> bool {
    let is_patch_file = Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("patch"));
    !is_patch_file && !SKIPPED.contains(&path)
}

#[cfg(test)]
mod tests {
    use super::{changed_lines, within_limit};

    #[test]
    fn lockfiles_patches_and_binaries_do_not_count() {
        let numstat = "10\t5\tcli/src/main.rs\n900\t0\tCargo.lock\n-\t-\tassets/icon.png\n400\t0\tchromium/patches/0101-screen.patch\n2\t1\tREADME.md\n";
        assert_eq!(changed_lines(numstat), 18);
    }

    #[test]
    fn limit_is_fifteen_hundred_lines() {
        assert!(within_limit(1_500, "main").is_ok());
        assert!(within_limit(1_501, "main").is_err());
    }
}
