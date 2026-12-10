//! Commands that read the page: `snapshot`.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::frame::Scope;
use crate::snapshot::{self, Labelled, MAX_CHARS};

/// Commands that read what is on the page.
#[derive(Clone, Copy, Subcommand)]
pub(crate) enum ReadCommand {
    /// Print the page as text, iframes included, with a ref such as @e12kqv on every element
    /// you can act on.
    Snapshot {
        /// Only elements with a ref, one per line.
        #[arg(short, long)]
        interactive: bool,
        /// The most characters of element lines; the rest are cut and counted.
        #[arg(long, default_value_t = MAX_CHARS)]
        max_chars: usize,
    },
}

pub(crate) fn run(context: &Context, command: ReadCommand) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let frame = &mut scope.frame;
    let output = match command {
        ReadCommand::Snapshot {
            interactive,
            max_chars,
        } => {
            let rendered = snapshot::take(frame, interactive, max_chars)?;
            let refs: Vec<Value> = rendered.refs.iter().map(Labelled::json).collect();
            let tab = scope.tab.short_id();
            Output {
                json: json!({"tab": tab, "snapshot": rendered.text, "refs": refs}),
                text: rendered.text,
            }
        }
    };
    scope.save(context)?;
    Ok(output)
}
