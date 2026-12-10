//! The commands that drive a named session's browser, and the function that runs each.

use std::path::PathBuf;

use clap::Subcommand;

use crate::commands::{self, Context, Move, Output};
use crate::dialog;
use crate::failure::Failure;
use crate::launch::Launch;

/// Commands that drive a named session's browser.
#[derive(Subcommand)]
pub(crate) enum SessionCommand {
    /// Open a page in the session's tab, starting the session's browser if needed.
    Open {
        url: String,
        #[command(flatten)]
        launch: Box<Launch>,
    },
    /// Go back one page.
    Back,
    /// Go forward one page.
    Forward,
    /// Load the page again.
    Reload,
    /// Print the tab's address or title.
    Get {
        #[command(subcommand)]
        what: Get,
    },
    /// List, open, select or close tabs. Lists them with no subcommand.
    Tab {
        #[command(subcommand)]
        action: Option<TabAction>,
    },
    /// Open a window; `tab list` lists its tab with the others.
    Window {
        #[command(subcommand)]
        action: WindowAction,
    },
    /// Save a PNG of the tab.
    Screenshot {
        #[arg(default_value = "screenshot.png")]
        path: PathBuf,
        /// The whole page, not just the visible part. Chromium resizes the page to capture it,
        /// which fires `resize` events the page can see.
        #[arg(long)]
        full: bool,
    },
    /// Stop the session's browser.
    Close,
    /// List running sessions.
    Sessions,
}

#[derive(Subcommand)]
pub(crate) enum Get {
    Url,
    Title,
}

#[derive(Subcommand)]
pub(crate) enum TabAction {
    /// List the tabs; `*` marks the one commands use.
    List,
    /// Open a tab, optionally at an address, and use it from now on.
    New { url: Option<String> },
    /// Use the tab named by `--tab` from now on.
    Select { tab: String },
    /// Close the tab named by `--tab`, or the current one.
    Close,
}

#[derive(Subcommand)]
pub(crate) enum WindowAction {
    /// Open a window, optionally at an address, and use its tab from now on.
    New { url: Option<String> },
}

/// Runs a session command beside the dialog guard. A command that calls no page runs without
/// it, and `open` places its own, after it starts the browser.
pub(crate) fn run(command: SessionCommand, context: &Context) -> Result<Output, Failure> {
    if matches!(command, SessionCommand::Open { .. }) || !calls_pages(&command) {
        return session_command(command, context);
    }
    dialog::guarded(context, || session_command(command, context))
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
    )
}

/// Runs one session command.
pub(crate) fn session_command(
    command: SessionCommand,
    context: &Context,
) -> Result<Output, Failure> {
    match command {
        SessionCommand::Open { url, launch } => commands::open(context, &url, &launch.options()),
        SessionCommand::Back => commands::travel(context, Move::Back),
        SessionCommand::Forward => commands::travel(context, Move::Forward),
        SessionCommand::Reload => commands::travel(context, Move::Reload),
        SessionCommand::Get { what } => commands::get(context, matches!(what, Get::Title)),
        SessionCommand::Tab { action } => match action {
            None | Some(TabAction::List) => commands::tabs(context),
            Some(TabAction::New { url }) => commands::new_tab(context, url.as_deref(), false),
            Some(TabAction::Select { tab }) => commands::select_tab(context, &tab),
            Some(TabAction::Close) => commands::close_tab(context),
        },
        SessionCommand::Window {
            action: WindowAction::New { url },
        } => commands::new_tab(context, url.as_deref(), true),
        SessionCommand::Screenshot { path, full } => commands::screenshot(context, &path, full),
        SessionCommand::Close => commands::close(context),
        SessionCommand::Sessions => commands::sessions(&context.store),
    }
}
