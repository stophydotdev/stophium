//! `snapshot`: the page as text, whole, scoped, or only what changed since the last one.

use clap::Args;
use serde_json::{Value, json};

use crate::cdp::frame::Frame;
use crate::cli::commands::{Context, Output};
use crate::cli::observe;
use crate::cli::snapshot::{Labelled, MAX_CHARS, Mode, Region};
use crate::failure::Result;

#[derive(Args)]
pub(crate) struct Snapshot {
    /// Only elements with a ref, one per line.
    #[arg(short, long)]
    interactive: bool,
    /// The most characters of element lines; the rest are cut and counted.
    #[arg(long, default_value_t = MAX_CHARS)]
    max_chars: usize,
    /// Only what changed since the last snapshot of the tab, or the whole page when it is a
    /// new one or most of it changed.
    #[arg(long)]
    diff: bool,
    /// Only part of the page: `interactive` elements with refs, the `main` content, what
    /// shows in the `viewport`. Combine them with commas.
    #[arg(long, value_enum, value_delimiter = ',')]
    scope: Vec<Region>,
    /// Only inside the element this ref or CSS selector names.
    #[arg(long)]
    within: Option<String>,
}

/// Reads the page in `frame`, the tab's whose short and full ids are `tab`, and keeps it as
/// the tab's last snapshot.
pub(super) fn run(
    context: &Context,
    frame: &mut Frame,
    (short, id): (&str, &str),
    flags: Snapshot,
) -> Result<Output> {
    let mut scope = flags.scope;
    scope.extend(flags.interactive.then_some(Region::Interactive));
    scope.sort();
    scope.dedup();
    let mode = Mode {
        max_chars: flags.max_chars,
        scope,
        within: flags.within,
    };
    if flags.diff {
        let mut seen = observe::look(context, frame, id, Some(mode))?;
        if let Some(fields) = seen.json.as_object_mut() {
            fields.insert("tab".to_owned(), short.into());
        }
        return Ok(seen);
    }
    let rendered = observe::fresh(context, frame, id, mode)?;
    let refs: Vec<Value> = rendered.refs.iter().map(Labelled::json).collect();
    Ok(Output {
        json: json!({"tab": short, "snapshot": rendered.text, "refs": refs}),
        text: rendered.text,
    })
}
