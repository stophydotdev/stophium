//! The tracking issue for a Chromium rebase: its title, its body, and whether to create or edit it.

use serde::Deserialize;

use crate::releases::Comparison;

/// Every tracking issue title starts with this, so the open issue is found whatever else its title says.
const TITLE_PREFIX: &str = "chromium-watch:";
const OVERDUE_AFTER_DAYS: i64 = 7;

/// An issue: as `gh issue list --json number,title,body` prints an open one, or one to write.
#[derive(Debug, Deserialize)]
pub(crate) struct Issue {
    #[serde(default)]
    pub(crate) number: u64,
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
    let commands: Vec<&str> = readme
        .lines()
        .skip_while(|line| line.trim_end() != "## Build")
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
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

/// The issue for a `comparison` that is behind by `days` since `since`.
pub(crate) fn issue(comparison: &Comparison, since: &str, days: i64, commands: &str) -> Issue {
    let Comparison { ours, stable, .. } = comparison;
    let urgency = if days > OVERDUE_AFTER_DAYS {
        " overdue,"
    } else {
        ""
    };
    let plural = if days == 1 { "" } else { "s" };
    Issue {
        number: 0,
        title: format!("{TITLE_PREFIX}{urgency} rebase onto Chrome {stable}"),
        body: format!(
            "Chrome stable is {stable}. It has been ahead of stophium since {since}. stophium is on {ours}, {days} day{plural} behind. The target is {OVERDUE_AFTER_DAYS} days or fewer.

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
pub(crate) fn plan(open: &[Issue], issue: &Issue) -> Action {
    let tracking = open
        .iter()
        .filter(|existing| existing.title.starts_with(TITLE_PREFIX))
        .min_by_key(|existing| existing.number);
    match tracking {
        None => Action::Create,
        Some(found) if found.title == issue.title && found.body == issue.body => Action::Keep,
        Some(found) => Action::Edit(found.number),
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Issue, build_commands, issue, plan};
    use crate::releases::{Comparison, Version};

    const README: &str = "# chromium\n\n## Layout\n\n```sh\nnot this\n```\n\n## Build\n\nA build needs disk.\n\n```sh\nchromium/build.sh fetch ~/w   # fetch\nchromium/build.sh check ~/w\n```\n\n## Write a patch\n\n```sh\nnor this\n```\n";

    fn behind(days: i64) -> Issue {
        let comparison = Comparison {
            ours: Version::parse("158.0.8127.107").unwrap(),
            stable: Version::parse("159.0.8154.58").unwrap(),
            stable_since: String::new(),
            behind: None,
        };
        issue(
            &comparison,
            "2026-12-08T19:47:09.111927Z",
            days,
            "chromium/build.sh check ~/w",
        )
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
    fn the_issue_carries_version_days_and_commands_and_escalates_after_seven_days() {
        let week = behind(7);
        assert_eq!(
            week.title,
            "chromium-watch: rebase onto Chrome 159.0.8154.58"
        );
        assert!(week.body.contains("158.0.8127.107, 7 days behind"));
        assert!(behind(1).body.contains("158.0.8127.107, 1 day behind"));
        assert!(week.body.contains("echo 159.0.8154.58 > chromium/VERSION"));
        assert!(
            week.body
                .contains("```sh\nchromium/build.sh check ~/w\n```")
        );
        assert_eq!(
            behind(8).title,
            "chromium-watch: overdue, rebase onto Chrome 159.0.8154.58"
        );
    }

    #[test]
    fn one_issue_is_created_then_edited_never_duplicated() {
        let (week, late) = (behind(3), behind(9));
        let open = |number, issue: &Issue| Issue {
            number,
            title: issue.title.clone(),
            body: issue.body.clone(),
        };
        let unrelated = Issue {
            number: 1,
            title: "Crash on start".to_owned(),
            body: String::new(),
        };
        assert_eq!(plan(&[], &week), Action::Create);
        assert_eq!(plan(&[unrelated], &week), Action::Create);
        let tracking = [open(30, &week), open(12, &week)];
        assert_eq!(plan(&tracking, &week), Action::Keep);
        assert_eq!(plan(&tracking, &late), Action::Edit(12));
    }
}
