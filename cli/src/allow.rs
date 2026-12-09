//! `--allow`: what a session may do beyond reading and acting on the page. Reading is always
//! allowed. Each capability reaches past the page, so the session must name it when it starts,
//! and nothing can add one to a running session.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::act::ActCommand;
use crate::capture::CaptureCommand;
use crate::commands::{Context, Output};
use crate::dialog;
use crate::failure::{Code, Failure, Result};
use crate::input::Pace;
use crate::limit::Limits;
use crate::network;
use crate::{SessionCommand, TabAction};

/// Something a session may do only when `--allow` named it as the session started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Capability {
    /// Run JavaScript in the page.
    Eval,
    /// Read or write files outside the working directory: uploads, PDFs, screenshots, videos,
    /// traces, and `file:` pages anywhere.
    Files,
    /// Save files the page downloads.
    Downloads,
    /// Intercept and change the page's requests.
    Route,
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.to_possible_value()
            .map_or(Ok(()), |value| f.write_str(value.get_name()))
    }
}

/// The flags of `open` and `mcp` that hold for as long as the session runs.
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct Allow {
    /// How fast clicks and typing go: `human` for pages that time their visitors, `fast`
    /// for the rest.
    #[arg(long, env = "STOPHIUM_PACE", value_enum, default_value_t)]
    pub(crate) pace: Pace,
    /// Let the session do more than read and act on the page, for as long as it runs.
    #[arg(long, value_delimiter = ',', value_name = "CAPABILITY,...")]
    #[expect(
        clippy::struct_field_names,
        reason = "clap names the `--allow` flag after its field"
    )]
    pub(crate) allow: Vec<Capability>,
    /// Cap what each command may spend: `time=30s` of wall clock, `bytes=20mb` from the network
    /// to its tab, `memory=1gb` resident in any one renderer. Any subset, joined by commas.
    /// Caps hold while a command runs; between commands the page runs unchecked.
    #[arg(long, env = "STOPHIUM_LIMIT", value_name = "KEY=VALUE,...")]
    pub(crate) limit: Option<Limits>,
}

/// Runs a session command beside the dialog guard, and one that acts on the page beside the
/// network recorder too, once the session allows what it needs. `open` places its own guard
/// and recorder, after it starts the browser.
pub(crate) fn run(command: SessionCommand, context: &Context) -> Result<Output> {
    if let Some(capability) = needed(&command) {
        check(&command, context, capability)?;
    }
    let outcome = if matches!(command, SessionCommand::Open { .. }) {
        crate::session_command(command, context)
    } else {
        dialog::guarded(context, || recorded(command, context))
    };
    context.budget.finish(outcome)
}

/// Runs `command`, beside the network recorder when it acts on the page.
fn recorded(command: SessionCommand, context: &Context) -> Result<Output> {
    if network::records(&command) {
        network::recorded(context, || crate::session_command(command, context))
    } else {
        crate::session_command(command, context)
    }
}

/// Fails with `denied` unless the running session, or else the `open` that starts it, allows
/// `capability`. Other commands on a session that is not running fail later with `no_session`.
fn check(command: &SessionCommand, context: &Context, capability: Capability) -> Result<()> {
    let granted = if let Some((record, _)) = context.browser()? {
        record.allowed
    } else if let SessionCommand::Open { allow, .. } = command {
        allow.allow.clone()
    } else {
        return Ok(());
    };
    if granted.contains(&capability) {
        return Ok(());
    }
    Err(Failure::new(
        Code::Denied,
        format!(
            "session `{}` was started without `--allow {capability}`",
            context.session
        ),
    ))
}

/// The capability `command` needs, if any.
fn needed(command: &SessionCommand) -> Option<Capability> {
    let paths: Vec<&Path> = if let SessionCommand::Screenshot { path, .. }
    | SessionCommand::Capture(CaptureCommand::Pdf { path }) = command
    {
        vec![path]
    } else if let SessionCommand::Act(ActCommand::Upload { paths, .. }) = command {
        paths.iter().map(PathBuf::as_path).collect()
    } else if let SessionCommand::Recording(command) = command {
        command.path().into_iter().collect()
    } else if let SessionCommand::Open { url, .. }
    | SessionCommand::Tab {
        action: Some(TabAction::New { url: Some(url) }),
    } = command
    {
        return is_file_url(url).then_some(Capability::Files);
    } else {
        return None;
    };
    paths
        .iter()
        .any(|path| !inside(path))
        .then_some(Capability::Files)
}

fn is_file_url(url: &str) -> bool {
    let url = url.trim_start().to_ascii_lowercase();
    url.strip_prefix("view-source:")
        .unwrap_or(&url)
        .starts_with("file:")
}

/// Whether `path` stays inside the working directory once `..` and symlinks resolve. Parts
/// that do not exist yet must be plain names.
fn inside(path: &Path) -> bool {
    let Ok(root) = std::env::current_dir().and_then(fs::canonicalize) else {
        return false;
    };
    let mut existing = root.join(path);
    let mut missing = Vec::new();
    loop {
        if let Ok(real) = existing.canonicalize() {
            let resolved = missing.iter().rev().fold(real, |at, name| at.join(name));
            return resolved.starts_with(&root);
        }
        let (Some(name), Some(parent)) = (existing.file_name(), existing.parent()) else {
            return false;
        };
        missing.push(name.to_owned());
        existing = parent.to_path_buf();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Capability, inside, needed, run};
    use crate::batch::Line;
    use crate::commands::Context;
    use crate::failure::{Code, Ran};
    use crate::session::Store;

    #[test]
    fn paths_count_as_inside_only_when_they_resolve_there() {
        assert!(inside(Path::new("shot.png")));
        assert!(inside(Path::new("not/made/yet.png")));
        assert!(inside(Path::new("src/../shot.png")));
        assert!(!inside(Path::new("../shot.png")));
        assert!(!inside(Path::new("not/../../shot.png")));
        assert!(!inside(Path::new("/shot.png")));
    }

    #[test]
    fn videos_and_traces_need_files_like_screenshots_when_they_leave_the_working_directory() {
        let needs = |words: &[&str]| {
            let argv: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            needed(&Line::parse(&argv).unwrap().command)
        };
        assert_eq!(needs(&["record", "start"]), None);
        assert_eq!(needs(&["record", "start", "out/flow.mp4"]), None);
        assert_eq!(needs(&["record", "stop"]), None);
        assert_eq!(needs(&["trace", "start"]), None);
        let files = Some(Capability::Files);
        assert_eq!(needs(&["record", "start", "../flow.webm"]), files);
        assert_eq!(needs(&["trace", "stop", "/tmp/trace.json"]), files);
    }

    #[test]
    fn file_pages_need_files_and_the_check_comes_before_launch() {
        let dir = std::env::temp_dir().join(format!(
            "stophium-allow-{:016x}",
            crate::identity::random_seed()
        ));
        let context = Context {
            store: Store::at(dir.join("sessions")),
            session: "allow".to_owned(),
            within: None,
            tab: None,
            held: None,
            capture: Vec::new(),
            budget: std::rc::Rc::default(),
        };
        let open = |extra: &[&str]| {
            let mut argv = vec!["open", "--chrome=/bin/false", "FILE:///etc/hosts"];
            argv.extend(extra);
            let argv: Vec<String> = argv.into_iter().map(str::to_owned).collect();
            run(Line::parse(&argv).unwrap().command, &context).unwrap_err()
        };
        let denied = open(&[]);
        assert_eq!((denied.code, denied.ran), (Code::Denied, Ran::No));
        assert_eq!(open(&["--allow", "eval,files"]).code, Code::Launch);
        std::fs::remove_dir_all(dir).ok();
    }
}
