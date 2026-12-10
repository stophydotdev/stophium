//! `cargo xtask chromium-watch`: keeps one open issue while stable Chrome is ahead of `chromium/VERSION`.

use std::fs;
use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::issue::{self, Action, Issue};
use crate::releases::{self, Version};

const RELEASES_URL: &str = "https://versionhistory.googleapis.com/v1/chrome/platforms/linux/channels/stable/versions/all/releases";

pub(crate) fn run(dry_run: bool) -> Result<(), String> {
    let read = |path| fs::read_to_string(path).map_err(|error| format!("{path}: {error}"));
    let ours = Version::parse(&read("chromium/VERSION")?)?;
    let page = crate::output(
        "curl",
        "--fail --silent --show-error --location --max-time 30 --retry 3 --get",
        &[
            RELEASES_URL,
            "--data-urlencode",
            "order_by=starttime desc",
            "--data-urlencode",
            "pageSize=100",
        ],
    )?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?;
    let now = i64::try_from(now.as_secs()).map_err(|error| error.to_string())?;
    let comparison = releases::compare(&page, ours, now)?;
    let issue = match &comparison.behind {
        Some((since, days)) => {
            let commands = issue::build_commands(&read("chromium/README.md")?)?;
            Some((since, issue::issue(&comparison, since, *days, &commands)))
        }
        None => None,
    };
    let head = format!(
        "stophium:      {ours}\nstable:        {}\nstable since:  {}\ndays behind:   {}",
        comparison.stable,
        comparison.stable_since,
        comparison.behind.as_ref().map_or(0, |(_, days)| *days)
    );
    let mut stdout = io::stdout().lock();
    let written = match &issue {
        Some((since, issue)) => writeln!(
            stdout,
            "{head}\nahead since:   {since}\n\ntitle: {}\n\n{}",
            issue.title, issue.body
        ),
        None => writeln!(stdout, "{head}\nstophium is current, no issue needed"),
    };
    written.map_err(|error| error.to_string())?;
    if let (Some((_, issue)), false) = (issue, dry_run) {
        writeln!(stdout, "{}", sync(&issue)?).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn sync(issue: &Issue) -> Result<String, String> {
    let repo = std::env::var("GITHUB_REPOSITORY").unwrap_or_default();
    let gh = |words: &str, fields: &[&str]| {
        let repo = ["--repo", repo.as_str()];
        let repo: &[&str] = if repo[1].is_empty() { &[] } else { &repo };
        crate::output("gh", words, &[fields, repo].concat())
    };
    let open = gh(
        "issue list --state open --limit 1000 --json number,title,body",
        &[],
    )?;
    let open: Vec<Issue> =
        serde_json::from_str(&open).map_err(|error| format!("gh issue list: {error}"))?;
    let fields = [
        "--title",
        issue.title.as_str(),
        "--body",
        issue.body.as_str(),
    ];
    Ok(match issue::plan(&open, issue) {
        Action::Create => format!("created {}", gh("issue create", &fields)?.trim()),
        Action::Edit(number) => {
            gh(&format!("issue edit {number}"), &fields)?;
            format!("updated issue {number}")
        }
        Action::Keep => "the open issue is already up to date".to_owned(),
    })
}
