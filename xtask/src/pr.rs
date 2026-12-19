//! Pull request size: a change small enough to review properly.

use crate::{GENERATED, Problems, has_extension};

const MAX_CHANGED_LINES: usize = 1_500;

pub(crate) fn check() -> Problems {
    let given = std::env::var("GITHUB_BASE_REF")
        .ok()
        .filter(|base| !base.is_empty());
    let base = given.as_deref().unwrap_or("main");
    let range = format!("origin/{base}...HEAD");
    match crate::output("git", "diff --numstat --find-renames", &[&range]) {
        Ok(numstat) => over_limit(changed_lines(&numstat), base)
            .into_iter()
            .collect(),
        Err(_) if given.is_none() => Vec::new(),
        Err(error) => vec![format!(
            "{range}: {error}. CI needs the full history: actions/checkout with fetch-depth: 0."
        )],
    }
}

fn over_limit(changed: usize, base: &str) -> Option<String> {
    (changed > MAX_CHANGED_LINES).then(|| format!(
        "{changed} changed lines against {base}, over {MAX_CHANGED_LINES}. Split it into pull requests that each solve one problem."
    ))
}

fn changed_lines(numstat: &str) -> usize {
    numstat
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let added = fields.next()?.parse::<usize>().ok()?;
            let deleted = fields.next()?.parse::<usize>().ok()?;
            let path = fields.next()?;
            let counted =
                path != "LICENSE" && !GENERATED.contains(&path) && !has_extension(path, "patch");
            counted.then_some(added + deleted)
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::{changed_lines, over_limit};

    #[test]
    fn lockfiles_patches_and_binaries_do_not_count_toward_the_limit() {
        let numstat = "10\t5\tstophium/src/main.rs\n900\t0\tCargo.lock\n-\t-\tassets/icon.png\n400\t0\tchromium/patches/0101-screen.patch\n2\t1\tREADME.md\n9\t9\tLICENSE\n";
        assert_eq!(changed_lines(numstat), 18);
        assert!(over_limit(1_500, "main").is_none());
        assert!(over_limit(1_501, "main").is_some());
    }
}
