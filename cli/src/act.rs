//! Commands that act on the page with real mouse and keyboard input. Elements are named by a
//! ref from `stophium snapshot`, or by a CSS selector.

mod perform;
mod ready;
mod scroll;
#[cfg(test)]
pub(crate) mod tests;

use clap::Subcommand;
use serde_json::json;

use crate::carried::Pointer;
use crate::commands::{Context, Output};
use crate::failure::{Failure, Ran, Result};
use crate::frame::{Frame, Scope};
use crate::input::Hand;
use crate::target::{self, Target};
use perform::{Action, Detail, perform};

/// Commands that act on the page.
#[derive(Subcommand)]
pub(crate) enum ActCommand {
    /// Click an element.
    Click { target: String },
    /// Double-click an element.
    Dblclick { target: String },
    /// Move the mouse onto an element.
    Hover { target: String },
    /// Focus an element.
    Focus { target: String },
    /// Tick a checkbox, radio or switch.
    Check { target: String },
    /// Untick a checkbox or switch.
    Uncheck { target: String },
    /// Scroll an element into view.
    Scrollintoview { target: String },
}

pub(crate) fn run(context: &Context, command: ActCommand) -> Result<Output> {
    match command {
        ActCommand::Click { target } => on(context, &target, &Action::Click),
        ActCommand::Dblclick { target } => on(context, &target, &Action::Dblclick),
        ActCommand::Hover { target } => on(context, &target, &Action::Hover),
        ActCommand::Focus { target } => on(context, &target, &Action::Focus),
        ActCommand::Check { target } => on(context, &target, &Action::Check),
        ActCommand::Uncheck { target } => on(context, &target, &Action::Uncheck),
        ActCommand::Scrollintoview { target } => on(context, &target, &Action::ScrollIntoView),
    }
}

/// Runs `act` in the session's frame with its hand, then saves the tab and where the mouse
/// ended up, even when the action failed partway. File pickers stay closed while it runs.
fn with_hand(
    context: &Context,
    act: impl FnOnce(&mut Frame, &mut Hand) -> Result<Output>,
) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let tab = scope.tab.id.clone();
    let last = scope.record.carried.mouse.take();
    let last = last.filter(|pointer| pointer.tab == tab);
    let last = last.map(|pointer| (pointer.at, pointer.held));
    let mut hand = Hand::new(&mut scope.frame, last)?;
    let intercept = json!({"enabled": true});
    scope
        .frame
        .top_send("Page.setInterceptFileChooserDialog", intercept)?;
    let outcome = act(&mut scope.frame, &mut hand);
    let (at, held) = (hand.mouse, hand.held);
    scope.record.carried.mouse = Some(Pointer { tab, at, held });
    match (outcome, scope.save(context)) {
        (outcome, Ok(())) => outcome,
        (Ok(_), Err(failure)) => Err(Failure {
            ran: Ran::Maybe,
            ..failure
        }),
        (Err(failure), Err(_)) => Err(failure),
    }
}

/// Does `action` to the element `target` names.
fn on(context: &Context, target: &str, action: &Action) -> Result<Output> {
    let target = Target::parse(target)?;
    with_hand(context, |frame, hand| {
        let element = target::find(frame, &target)?;
        let detail = perform(frame, hand, &element, action)?;
        Ok(done(action, &element.name, detail))
    })
}

/// What an action on the element `name` prints, with the fields `details` add to its JSON.
fn done(action: &Action, name: &str, details: impl IntoIterator<Item = Detail>) -> Output {
    let mut text = format!("{} {name}", action.done());
    let mut json = json!({"action": action.done(), "target": name});
    for (key, value) in details {
        if key == "file_chooser" {
            text = format!("{text}\n{}", perform::CHOOSER_KEPT_CLOSED);
        }
        if let Some(fields) = json.as_object_mut() {
            fields.insert(key.to_owned(), value);
        }
    }
    Output { text, json }
}
