//! `cargo xtask chromium-watch`: keeps one open issue while stable Chrome is ahead of `chromium/VERSION`.

use std::fs;
use std::io::{self, Write};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::Problems;
use crate::rebase_issue::{self, Action, Existing, Issue};
use crate::releases::{self, Comparison, Version};

const RELEASES_URL: &str = "https://versionhistory.googleapis.com/v1/chrome/platforms/linux/channels/stable/versions/all/releases";

pub(crate) fn run(args: &[String]) -> Result<(), Problems> {
    let dry_run = match args {
        [] => false,
        [flag] if flag == "--dry-run" => true,
        _ => {
            return Err(vec![
                "usage: cargo xtask chromium-watch [--dry-run]".to_owned(),
            ]);
        }
    };
    watch(dry_run).map_err(|problem| vec![problem])
}

fn watch(dry_run: bool) -> Result<(), String> {
    let ours = Version::parse(
        &fs::read_to_string("chromium/VERSION")
            .map_err(|error| format!("chromium/VERSION: {error}"))?,
    )?;
    let comparison = releases::compare(&fetch_releases()?, ours, now()?)?;
    let issue = match &comparison.behind {
        Some(behind) => {
            let readme = fs::read_to_string("chromium/README.md")
                .map_err(|error| format!("chromium/README.md: {error}"))?;
            let commands = rebase_issue::build_commands(&readme)?;
            Some(rebase_issue::issue(&comparison, behind, &commands))
        }
        None => None,
    };
    let mut stdout = io::stdout().lock();
    write_report(&mut stdout, &comparison, issue.as_ref()).map_err(|error| error.to_string())?;
    match (issue, dry_run) {
        (Some(issue), false) => sync_issue(&issue, &mut stdout),
        _ => Ok(()),
    }
}

fn write_report(
    out: &mut impl Write,
    comparison: &Comparison,
    issue: Option<&Issue>,
) -> io::Result<()> {
    let Comparison {
        ours,
        stable,
        stable_since,
        behind,
    } = comparison;
    writeln!(out, "stophium:      {ours}")?;
    writeln!(out, "stable:        {stable}")?;
    writeln!(out, "stable since:  {stable_since}")?;
    let days = behind.as_ref().map_or(0, |behind| behind.days);
    writeln!(out, "days behind:   {days}")?;
    match (behind, issue) {
        (Some(behind), Some(issue)) => {
            writeln!(out, "ahead since:   {}", behind.since)?;
            writeln!(out, "\ntitle: {}\n\n{}", issue.title, issue.body)
        }
        _ => writeln!(out, "stophium is current, no issue needed"),
    }
}

fn sync_issue(issue: &Issue, out: &mut impl Write) -> Result<(), String> {
    let repo = std::env::var("GITHUB_REPOSITORY")
        .ok()
        .filter(|repo| !repo.is_empty());
    let repo_args: Vec<&str> = repo
        .iter()
        .flat_map(|repo| ["--repo", repo.as_str()])
        .collect();
    let list = gh(
        &[
            "issue",
            "list",
            "--state",
            "open",
            "--limit",
            "1000",
            "--json",
            "number,title,body",
        ],
        &repo_args,
    )?;
    let open: Vec<Existing> =
        serde_json::from_str(&list).map_err(|error| format!("gh issue list: {error}"))?;
    let message = match rebase_issue::plan(&open, issue) {
        Action::Create => {
            let url = gh(
                &[
                    "issue",
                    "create",
                    "--title",
                    &issue.title,
                    "--body",
                    &issue.body,
                ],
                &repo_args,
            )?;
            format!("created {}", url.trim())
        }
        Action::Edit(number) => {
            let number = number.to_string();
            gh(
                &[
                    "issue",
                    "edit",
                    &number,
                    "--title",
                    &issue.title,
                    "--body",
                    &issue.body,
                ],
                &repo_args,
            )?;
            format!("updated issue {number}")
        }
        Action::Keep => "the open issue is already up to date".to_owned(),
    };
    writeln!(out, "{message}").map_err(|error| error.to_string())
}

fn gh(args: &[&str], repo_args: &[&str]) -> Result<String, String> {
    command_output(Command::new("gh").args(args).args(repo_args))
}

fn fetch_releases() -> Result<String, String> {
    command_output(
        Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--max-time",
                "30",
                "--retry",
                "3",
            ])
            .args(["--get", RELEASES_URL])
            .args(["--data-urlencode", "order_by=starttime desc"])
            .args(["--data-urlencode", "pageSize=100"]),
    )
}

fn command_output(command: &mut Command) -> Result<String, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn now() -> Result<i64, String> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?;
    i64::try_from(elapsed.as_secs()).map_err(|error| error.to_string())
}
