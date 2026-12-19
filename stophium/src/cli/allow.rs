//! `--allow`: what a session may do beyond reading and acting on the page. Reading is always
//! allowed. Each capability reaches past the page, so the session must name it when it starts,
//! and nothing can add one to a running session.

use std::fs;
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::browser::limit::Limits;
use crate::cli::act::ActCommand;
use crate::cli::budget;
use crate::cli::capture::CaptureCommand;
use crate::cli::commands::{Context, Output};
use crate::cli::dispatch::{Get, WindowAction};
use crate::cli::flow::FlowCommand;
use crate::cli::network::{NetworkCommand, ReportCommand, route};
use crate::failure::{Code, Failure, Result};
use crate::{
    cli::cookies, cli::dialog, cli::dispatch::SessionCommand, cli::dispatch::TabAction,
    cli::network, cli::overrides,
};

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
    /// Save, load or import cookies and localStorage with `state`. Whoever types `state` on
    /// the command line grants it; an `mcp` client needs it, and no tool runs `state` yet.
    State,
    /// Save logins and log in with them through `auth`. Whoever types `auth` on the command
    /// line grants it; an `mcp` client needs it, and no tool runs `auth` yet.
    Auth,
}

/// What only the person at the command line grants by typing the command: an `mcp` client
/// needs each named in `mcp --allow`.
const PERSONAL: [Capability; 2] = [Capability::State, Capability::Auth];

/// The flags of `open` and `mcp` that hold for as long as the session runs.
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct Allow {
    /// Let the session do more than read and act on the page, for as long as it runs.
    #[arg(long, value_delimiter = ',', value_name = "CAPABILITY,...")]
    pub(crate) allow: Vec<Capability>,
    /// Cap what each command may spend: `time=30s` of wall clock, `bytes=20mb` from the network
    /// to its tab, `memory=1gb` resident in any one renderer. Any subset, joined by commas.
    /// Caps hold while a command runs; between commands the page runs unchecked.
    #[arg(long, env = "STOPHIUM_LIMIT", value_name = "KEY=VALUE,...")]
    pub(crate) limit: Option<Limits>,
}

/// Runs a session command once the session allows what it needs: see [`guarded`]. `open`
/// places its own dialog guard and network recorder, after it starts the browser.
pub(crate) fn run(command: SessionCommand, context: &Context) -> Result<Output> {
    for capability in needed(&command) {
        check(&command, context, capability)?;
    }
    if matches!(command, SessionCommand::Open { .. }) {
        let outcome = crate::cli::dispatch::session_command(command, context);
        crate::cli::watch::ended();
        return budget::finish(&context.budget, outcome);
    }
    guarded(command, context)
}

/// Runs a session command beside the dialog guard and the session's overrides, and one that
/// acts on the page beside the network recorder too, without checking what the session allows.
/// A command that calls no page runs beside neither, also where a long-lived `batch` or `mcp`
/// keeps them, so it prints what it prints on its own.
pub(crate) fn guarded(command: SessionCommand, context: &Context) -> Result<Output> {
    let records = network::records(&command);
    let pages = calls_pages(&command);
    let run = || crate::cli::dispatch::session_command(command, context);
    let recorded = || {
        if records {
            network::recorded(context, run)
        } else {
            run()
        }
    };
    let outcome = if pages {
        dialog::guarded(context, || overrides::applied(context, recorded))
    } else {
        recorded()
    };
    crate::cli::watch::ended();
    budget::finish(&context.budget, outcome)
}

/// Whether `command` calls a page, which a dialog can hold and which can run script for it.
/// The rest call only the browser, or read the session's files.
fn calls_pages(command: &SessionCommand) -> bool {
    !matches!(
        command,
        SessionCommand::Get {
            what: Get::Url | Get::Title,
        } | SessionCommand::Tab {
            action: None | Some(TabAction::List),
        } | SessionCommand::Sessions
            | SessionCommand::Cookies {
                action: None | Some(cookies::Action::Get),
            }
            | SessionCommand::Flow(FlowCommand::Dialog { .. })
            | SessionCommand::Set { .. }
            | SessionCommand::Report(_)
    )
}

/// Fails with `denied` unless the running session, or else the `open` that starts it, allows
/// `capability`. A context's own grants, which `mcp` sets, are the only ones it has. Other
/// commands on a session that is not running fail later with `no_session`. A record that grants
/// it settles the check without connecting: a command on a browser that is gone fails later all
/// the same.
fn check(command: &SessionCommand, context: &Context, capability: Capability) -> Result<()> {
    let name = format!("{capability:?}").to_lowercase();
    if let Some(granted) = &context.granted {
        if granted.contains(&capability) {
            return Ok(());
        }
        let message = format!("`stophium mcp` was started without `--allow {name}`");
        return Err(Failure::new(Code::Denied, message));
    }
    if PERSONAL.contains(&capability) {
        return Ok(());
    }
    let recorded = context.record().ok().flatten();
    if recorded.is_some_and(|record| record.allowed.contains(&capability)) {
        return Ok(());
    }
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
    let session = &context.session;
    let message = format!("session `{session}` was started without `--allow {name}`");
    Err(Failure::new(Code::Denied, message))
}

/// The capabilities `command` needs, in the order they are checked.
fn needed(command: &SessionCommand) -> Vec<Capability> {
    let paths: Vec<&Path> = if let SessionCommand::Screenshot { path, .. }
    | SessionCommand::Capture(CaptureCommand::Pdf { path }) = command
    {
        vec![path]
    } else if let SessionCommand::Act(ActCommand::Upload { paths, .. }) = command {
        paths.iter().map(PathBuf::as_path).collect()
    } else if let SessionCommand::Recording(command) = command {
        command.path().into_iter().collect()
    } else if let SessionCommand::State { .. } = command {
        return vec![Capability::State];
    } else if let SessionCommand::Auth { .. } = command {
        return vec![Capability::Auth];
    } else if let SessionCommand::Eval(eval) = command {
        let file = eval.file.as_deref().filter(|path| !inside(path));
        return [Some(Capability::Eval), file.map(|_| Capability::Files)]
            .into_iter()
            .flatten()
            .collect();
    } else if let SessionCommand::Report(ReportCommand::Network(NetworkCommand::Route(route))) =
        command
    {
        let file = route::body_file(route).filter(|path| !inside(path));
        return [Some(Capability::Route), file.map(|_| Capability::Files)]
            .into_iter()
            .flatten()
            .collect();
    } else if let SessionCommand::Flow(FlowCommand::Wait(wait)) = command {
        return wait
            .script()
            .then_some(Capability::Eval)
            .into_iter()
            .collect();
    } else if let SessionCommand::Open { url, .. }
    | SessionCommand::Tab {
        action: Some(TabAction::New { url: Some(url) }),
    }
    | SessionCommand::Window {
        action: WindowAction::New { url: Some(url) },
    } = command
    {
        let url = url.trim_start().to_ascii_lowercase();
        let url = url.strip_prefix("view-source:").unwrap_or(&url);
        return url
            .starts_with("file:")
            .then_some(Capability::Files)
            .into_iter()
            .collect();
    } else {
        return Vec::new();
    };
    let outside = paths.iter().any(|path| !inside(path));
    outside.then_some(Capability::Files).into_iter().collect()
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
    use crate::cli::batch::Line;
    use crate::cli::dispatch::SessionCommand;
    use crate::cli::testing::Session;
    use crate::failure::{Code, Ran};

    fn command(words: &str) -> SessionCommand {
        let argv: Vec<String> = words.split(' ').map(str::to_owned).collect();
        Line::parse(&argv).unwrap().command
    }

    #[test]
    fn paths_need_files_only_when_they_resolve_outside_the_working_directory() {
        let inner = ["shot.png", "not/made/yet.png", "src/../shot.png"];
        assert!(inner.iter().all(|path| inside(Path::new(path))));
        let outer = ["../shot.png", "not/../../shot.png", "/shot.png"];
        assert!(!outer.iter().any(|path| inside(Path::new(path))));
        let free = "record start,record start out/a.mp4,record stop,trace start";
        assert!(
            free.split(',')
                .all(|words| needed(&command(words)).is_empty())
        );
        let files = "record start ../a.webm,trace stop /tmp/t.json,tab new view-source:FILE:///a";
        let files = files.split(',').map(|words| needed(&command(words)));
        assert!(files.into_iter().all(|needs| needs == [Capability::Files]));
        let (eval, file) = (Capability::Eval, Capability::Files);
        assert_eq!(needed(&command("eval --file a.js")), [eval]);
        assert_eq!(needed(&command("eval --file ../a.js")), [eval, file]);
    }

    #[test]
    fn file_pages_need_files_and_the_check_comes_before_launch() {
        let session = Session::new();
        let open = |allow| {
            let words = format!("open --chrome=/bin/false{allow} FILE:///etc/hosts");
            run(command(&words), &session.context).unwrap_err()
        };
        let denied = open("");
        assert_eq!((denied.code, denied.ran), (Code::Denied, Ran::No));
        assert!(
            denied.message.ends_with("without `--allow files`"),
            "{}",
            denied.message
        );
        assert_eq!(open(" --allow eval,files").code, Code::Launch);
    }
}
