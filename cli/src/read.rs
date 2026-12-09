//! Commands that read the page: `snapshot`.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::frame::Scope;
use crate::snapshot::{self, Options};

/// Commands that read what is on the page.
#[derive(Clone, Copy, Subcommand)]
pub(crate) enum ReadCommand {
    /// Print the page as text, with a ref such as @e12kqv on every element you can act on.
    Snapshot {
        /// Only elements with a ref, one per line.
        #[arg(short, long)]
        interactive: bool,
        /// The most characters of element lines; the rest are cut and counted.
        #[arg(long, default_value_t = Options::default().max_chars)]
        max_chars: usize,
    },
}

pub(crate) fn run(context: &Context, command: ReadCommand) -> Result<Output> {
    match command {
        ReadCommand::Snapshot {
            interactive,
            max_chars,
        } => snapshot(
            context,
            Options {
                interactive,
                max_chars,
            },
        ),
    }
}

fn snapshot(context: &Context, options: Options) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let rendered = snapshot::take(&mut scope.frame, options)?;
    scope.save(context)?;
    let refs: Vec<Value> = rendered.refs.iter().map(snapshot::Labelled::json).collect();
    Ok(Output {
        json: json!({"tab": scope.tab.short_id(), "snapshot": rendered.text, "refs": refs}),
        text: rendered.text,
    })
}
