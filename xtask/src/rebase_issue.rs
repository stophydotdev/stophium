//! The tracking issue for a Chromium rebase: its title, its body, and whether to create or edit it.

use serde::Deserialize;

use crate::releases::{Behind, Comparison};

/// Every tracking issue title starts with this, so the open issue is found whatever else its title says.
pub(crate) const TITLE_PREFIX: &str = "chromium-watch:";
const OVERDUE_AFTER_DAYS: i64 = 7;

/// An open issue as `gh issue list --json number,title,body` prints it.
#[derive(Debug, Deserialize)]
pub(crate) struct Existing {
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) body: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Issue {
    pub(crate) title: String,
    pub(crate) body: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Create,
    Edit(u64),
    Keep,
}

/// The `sh` block under `## Build` in `chromium/README.md`.
pub(crate) fn build_commands(readme: &str) -> Result<String, String> {
    let section = readme
        .lines()
        .skip_while(|line| line.trim_end() != "## Build")
        .skip(1)
        .take_while(|line| !line.starts_with("## "));
    let commands: Vec<&str> = section
        .skip_while(|line| !line.starts_with("```sh"))
        .skip(1)
        .take_while(|line| !line.starts_with("```"))
        .collect();
    if commands.is_empty() {
        Err("chromium/README.md has no sh block under ## Build".to_owned())
    } else {
        Ok(commands.join("\n"))
    }
}

pub(crate) fn issue(comparison: &Comparison, behind: &Behind, commands: &str) -> Issue {
    let Comparison { ours, stable, .. } = comparison;
    let urgency = if behind.days > OVERDUE_AFTER_DAYS {
        " overdue,"
    } else {
        ""
    };
    let days = match behind.days {
        1 => "1 day".to_owned(),
        days => format!("{days} days"),
    };
    let since = &behind.since;
    Issue {
        title: format!("{TITLE_PREFIX}{urgency} rebase onto Chrome {stable}"),
        body: format!(
            "Chrome stable is {stable}. It has been ahead of stophium since {since}. stophium is on {ours}, {days} behind. The target is {OVERDUE_AFTER_DAYS} days or fewer.

To rebase:

1. Write the new version: `echo {stable} > chromium/VERSION`
2. Run the build from `chromium/README.md`:

```sh
{commands}
```

3. If `check` fails on a patch, fix that patch (see \"Write a patch\" in `chromium/README.md`), then open a PR.

`cargo xtask chromium-watch` keeps this issue up to date as stable moves. A PR that rebases onto Chrome {stable} or newer lets it be closed.
"
        ),
    }
}

/// Edits the lowest numbered open tracking issue, or creates one when none is open.
pub(crate) fn plan(open: &[Existing], issue: &Issue) -> Action {
    let tracking = open
        .iter()
        .filter(|existing| existing.title.starts_with(TITLE_PREFIX))
        .min_by_key(|existing| existing.number);
    match tracking {
        None => Action::Create,
        Some(existing) if existing.title == issue.title && existing.body == issue.body => {
            Action::Keep
        }
        Some(existing) => Action::Edit(existing.number),
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Existing, Issue, build_commands, issue, plan};
    use crate::releases::{Behind, Comparison, Version};

    const README: &str = "# chromium\n\n## Layout\n\n```sh\nnot this\n```\n\n## Build\n\nA build needs disk.\n\n```sh\nchromium/build.sh fetch ~/w   # fetch\nchromium/build.sh check ~/w\n```\n\n## Write a patch\n\n```sh\nnor this\n```\n";

    fn comparison(days: i64) -> (Comparison, Behind) {
        let version = |text| Version::parse(text).unwrap();
        let behind = || Behind {
            since: "2026-12-08T19:47:09.111927Z".to_owned(),
            days,
        };
        (
            Comparison {
                ours: version("158.0.8127.107"),
                stable: version("159.0.8154.58"),
                stable_since: "2026-12-08T19:47:09.111927Z".to_owned(),
                behind: Some(behind()),
            },
            behind(),
        )
    }

    fn existing(number: u64, issue: &Issue) -> Existing {
        Existing {
            number,
            title: issue.title.clone(),
            body: issue.body.clone(),
        }
    }

    #[test]
    fn commands_come_from_the_sh_block_under_build() {
        assert_eq!(
            build_commands(README).unwrap(),
            "chromium/build.sh fetch ~/w   # fetch\nchromium/build.sh check ~/w"
        );
        assert!(build_commands("## Build\n\nno block\n").is_err());
    }

    #[test]
    fn the_issue_carries_version_days_and_commands() {
        let (comparison, behind) = comparison(3);
        let issue = issue(&comparison, &behind, "chromium/build.sh check ~/w");
        assert_eq!(
            issue.title,
            "chromium-watch: rebase onto Chrome 159.0.8154.58"
        );
        assert!(issue.body.contains("158.0.8127.107, 3 days behind"));
        assert!(issue.body.contains("echo 159.0.8154.58 > chromium/VERSION"));
        assert!(
            issue
                .body
                .contains("```sh\nchromium/build.sh check ~/w\n```")
        );
    }

    #[test]
    fn the_title_escalates_after_seven_days_and_keeps_its_prefix() {
        let (week, week_behind) = comparison(7);
        let (late, late_behind) = comparison(8);
        let week = issue(&week, &week_behind, "x");
        let late = issue(&late, &late_behind, "x");
        assert_eq!(
            late.title,
            "chromium-watch: overdue, rebase onto Chrome 159.0.8154.58"
        );
        assert!(week.title.starts_with(super::TITLE_PREFIX));
        assert!(late.title.starts_with(super::TITLE_PREFIX));
    }

    #[test]
    fn one_issue_is_created_then_edited_never_duplicated() {
        let (week, week_behind) = comparison(3);
        let (late, late_behind) = comparison(9);
        let week = issue(&week, &week_behind, "x");
        let late = issue(&late, &late_behind, "x");
        let unrelated = Existing {
            number: 1,
            title: "Crash on start".to_owned(),
            body: String::new(),
        };
        assert_eq!(plan(&[], &week), Action::Create);
        assert_eq!(plan(&[unrelated], &week), Action::Create);
        let open = [existing(30, &week), existing(12, &week)];
        assert_eq!(plan(&open, &week), Action::Keep);
        assert_eq!(plan(&open, &late), Action::Edit(12));
    }
}
