//! The commands that drive a named session's browser, and the function that runs each.

use clap::Subcommand;

use crate::commands::{self, Context, Output};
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
    /// Stop the session's browser.
    Close,
}

/// Runs one session command.
pub(crate) fn session_command(
    command: SessionCommand,
    context: &Context,
) -> Result<Output, Failure> {
    match command {
        SessionCommand::Open { url, launch } => commands::open(context, &url, &launch.options()),
        SessionCommand::Close => commands::close(context),
    }
}
