//! The commands that drive a named session's browser, and the function that runs each.

use std::path::PathBuf;

use clap::Subcommand;

use crate::commands::{self, Context, Move, Output};
use crate::failure::Failure;
use crate::launch::{self, Launch};
use crate::wait;
use crate::{
    act, allow, auth, capture, challenge, contexts, cookies, downloads, flow, network, read,
    recording, set, state, storage,
};

/// Commands that drive a named session's browser.
#[derive(Subcommand)]
pub(crate) enum SessionCommand {
    /// Open a page in the session's tab, starting the session's browser if needed.
    Open {
        url: String,
        #[command(flatten)]
        launch: Box<Launch>,
        #[command(flatten)]
        allow: allow::Allow,
        #[command(flatten)]
        challenge: challenge::Wait,
        /// Load cookies and localStorage from this state file when this starts the browser.
        #[arg(long)]
        state: Option<PathBuf>,
        /// The load state to wait for. `domcontentloaded` returns before images, fonts and
        /// other subresources finish, which suits reading text.
        #[arg(long, value_enum, default_value = "load")]
        until: wait::Load,
    },
    /// Go back one page.
    Back(challenge::Wait),
    /// Go forward one page.
    Forward(challenge::Wait),
    /// Load the page again.
    Reload(challenge::Wait),
    /// Print the bot challenge the tab shows, as vendor (kind), or `none`.
    Challenge,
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
        /// The whole page, not just the visible part, up to 15,000 px tall. Chromium resizes
        /// the page to capture it, which fires `resize` events the page can see. First it
        /// scrolls the page through with the mouse wheel, so lazy-loaded content appears: the
        /// page sees wheel and scroll events over its middle and
        /// `IntersectionObserver` callbacks, and it ends where it began. Scrollers inside the
        /// page are not expanded.
        #[arg(long)]
        full: bool,
        /// Draw a numbered box on each element with a ref, and print which number is which.
        #[arg(long)]
        marks: bool,
    },
    /// Stop the session's browser; with `--context`, close only that context.
    Close,
    /// Make, close or list isolated browser contexts in the session's browser.
    Context {
        #[command(subcommand)]
        action: contexts::ContextAction,
    },
    /// List running sessions.
    Sessions,
    /// Print, set or clear cookies. Prints them with no subcommand.
    Cookies {
        #[command(subcommand)]
        action: Option<cookies::Action>,
    },
    /// Read or write the tab's localStorage or sessionStorage. Prints it with no subcommand.
    Storage {
        area: storage::Area,
        #[command(subcommand)]
        action: Option<storage::Action>,
    },
    /// Save, load or import cookies and localStorage.
    State {
        #[command(subcommand)]
        action: state::Action,
    },
    /// Save logins in an encrypted vault and log in with them.
    Auth {
        #[command(subcommand)]
        action: auth::Action,
    },
    #[command(flatten)]
    Read(read::ReadCommand),
    #[command(flatten)]
    Act(act::ActCommand),
    #[command(flatten)]
    Flow(flow::FlowCommand),
    #[command(flatten)]
    Capture(capture::CaptureCommand),
    /// Run JavaScript in the page and print its value. Needs a session started with
    /// `--allow eval`; the page can see what the script does.
    Eval(crate::eval::Eval),
    /// Override the viewport, device, location, network or media of every tab, while
    /// commands run.
    Set {
        #[command(subcommand)]
        what: set::SetCommand,
    },
    /// Outline an element with DevTools' overlay, for screenshots and headed debugging, from
    /// the next command on, while commands run. With no element, remove the outline.
    Highlight { target: Option<String> },
    /// Move the files the page finished downloading into the working directory, and print
    /// them. Needs a session started with `--allow downloads`; files over 100 MB, past
    /// 500 MB in all or past 200 files are dropped.
    Downloads {
        /// Wait up to this many milliseconds for a download to finish.
        #[arg(long, value_name = "MS", default_value_t = 0)]
        wait: u64,
    },
    #[command(flatten)]
    Report(network::ReportCommand),
    #[command(flatten)]
    Recording(recording::RecordingCommand),
}

#[derive(Subcommand)]
pub(crate) enum Get {
    Url,
    Title,
    #[command(flatten)]
    Element(read::GetElement),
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

/// Runs one session command.
pub(crate) fn session_command(
    command: SessionCommand,
    context: &Context,
) -> Result<Output, Failure> {
    match command {
        SessionCommand::Open {
            url,
            launch,
            allow,
            challenge,
            state,
            until,
        } => {
            let options = launch::Options {
                allowed: allow.allow,
                limits: allow.limit.unwrap_or_default(),
                ..launch.options()?
            };
            let open = || {
                commands::open(
                    context,
                    &url,
                    &options,
                    commands::Arrival {
                        until,
                        challenge: challenge.wait,
                    },
                )
            };
            match state {
                Some(path) => state::open(context, &options, &path, open),
                None => open(),
            }
        }
        SessionCommand::Back(wait) => commands::travel(context, Move::Back, wait.wait),
        SessionCommand::Forward(wait) => commands::travel(context, Move::Forward, wait.wait),
        SessionCommand::Reload(wait) => commands::travel(context, Move::Reload, wait.wait),
        SessionCommand::Challenge => challenge::check(context),
        SessionCommand::Get {
            what: Get::Element(what),
        } => read::get(context, &what),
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
        SessionCommand::Screenshot { path, full, marks } if marks => {
            capture::marked(context, &path, full)
        }
        SessionCommand::Screenshot { path, full, .. } => commands::screenshot(context, &path, full),
        SessionCommand::Close => match &context.within {
            Some(name) => contexts::close(context, name),
            None => commands::close(context),
        },
        SessionCommand::Context { action } => contexts::run(context, action),
        SessionCommand::Sessions => commands::sessions(&context.store),
        SessionCommand::Cookies { action } => cookies::run(context, action),
        SessionCommand::Storage { area, action } => storage::run(context, area, action),
        SessionCommand::State { action } => state::run(context, action),
        SessionCommand::Auth { action } => auth::run(context, action),
        SessionCommand::Read(command) => read::run(context, command),
        SessionCommand::Act(command) => act::run(context, command),
        SessionCommand::Flow(command) => flow::run(context, command),
        SessionCommand::Capture(command) => capture::run(context, command),
        SessionCommand::Eval(eval) => crate::eval::run(context, eval),
        SessionCommand::Set { what } => set::run(context, what),
        SessionCommand::Highlight { target } => set::highlight(context, target.as_deref()),
        SessionCommand::Downloads { wait } => downloads::run(context, wait),
        SessionCommand::Report(command) => network::run(context, command),
        SessionCommand::Recording(command) => recording::run(context, command),
    }
}
