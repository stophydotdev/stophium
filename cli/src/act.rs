//! Commands that act on the page with real mouse and keyboard input. Elements are named by a
//! ref from `stophium snapshot`, or by a CSS selector.

mod perform;
mod ready;
#[cfg(test)]
mod tests;

use clap::Subcommand;
use serde_json::{Value, json};

use crate::carried::Pointer;
use crate::commands::{Context, Output};
use crate::failure::{Failure, Ran, Result};
use crate::frame::{Frame, Scope};
use crate::input::Hand;
use crate::target::{self, Target};
use perform::{Action, perform};

/// Commands that act on the page.
#[derive(Subcommand)]
pub(crate) enum ActCommand {
    /// Click an element.
    Click { target: String },
    /// Double-click an element.
    Dblclick { target: String },
    /// Replace the text in a field.
    Fill { target: String, text: String },
    /// Type into a field one key at a time, at the cursor, keeping what is there.
    Type { target: String, text: String },
    /// Press a key in the focused element, such as Enter, Tab or Control+a.
    Press { key: String },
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
    /// Type text or press a key in the focused element.
    Keyboard {
        #[command(subcommand)]
        action: KeyboardAction,
    },
}

#[derive(Subcommand)]
pub(crate) enum KeyboardAction {
    Type { text: String },
    Press { key: String },
}

pub(crate) fn run(context: &Context, command: ActCommand) -> Result<Output> {
    let (target, action) = match command {
        ActCommand::Click { target } => (target, Action::Click),
        ActCommand::Dblclick { target } => (target, Action::Dblclick),
        ActCommand::Fill { target, text } => (target, Action::Fill(text)),
        ActCommand::Type { target, text } => (target, Action::Type(text)),
        ActCommand::Hover { target } => (target, Action::Hover),
        ActCommand::Focus { target } => (target, Action::Focus),
        ActCommand::Check { target } => (target, Action::Check),
        ActCommand::Uncheck { target } => (target, Action::Uncheck),
        ActCommand::Scrollintoview { target } => (target, Action::ScrollIntoView),
        ActCommand::Press { key } => {
            return freehand(context, Free::Keys(KeyboardAction::Press { key }));
        }
        ActCommand::Keyboard { action } => return freehand(context, Free::Keys(action)),
    };
    let target = Target::parse(&target)?;
    with_hand(context, |frame, hand| {
        let element = target::find(frame, &target)?;
        let details = perform(frame, hand, &element, &action)?;
        Ok(done(&action, &element.name, details))
    })
}

/// Runs `act` in the session's frame with its hand, then saves the tab and where the mouse
/// ended up, even when the action failed partway. File pickers stay closed while it runs.
fn with_hand(
    context: &Context,
    act: impl FnOnce(&mut Frame, &mut Hand) -> Result<Output>,
) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let tab = scope.tab.id.clone();
    let last = scope.record.carried.mouse.as_ref();
    let last = last
        .filter(|pointer| pointer.tab == tab)
        .map(|pointer| (pointer.at, pointer.held));
    let mut hand = Hand::new(&mut scope.frame, last)?;
    scope.frame.call(
        "Page.setInterceptFileChooserDialog",
        json!({"enabled": true}),
    )?;
    let outcome = act(&mut scope.frame, &mut hand);
    scope.record.carried.mouse = Some(Pointer {
        tab,
        at: hand.mouse,
        held: hand.held,
    });
    match (outcome, scope.save(context)) {
        (outcome, Ok(())) => outcome,
        (Ok(_), Err(failure)) => Err(Failure {
            ran: Ran::Maybe,
            ..failure
        }),
        (Err(failure), Err(_)) => Err(failure),
    }
}

fn done(action: &Action, name: &str, details: Value) -> Output {
    let mut text = format!("{} {name}", action.done());
    if details.get("file_chooser").is_some() {
        text = format!("{text}\n{}", perform::CHOOSER_KEPT_CLOSED);
    }
    let mut json = json!({"action": action.done(), "target": name});
    if let (Some(fields), Value::Object(details)) = (json.as_object_mut(), details) {
        fields.extend(details);
    }
    Output { text, json }
}

/// Input that needs no element.
enum Free {
    /// Keys for the focused element.
    Keys(KeyboardAction),
}

fn freehand(context: &Context, input: Free) -> Result<Output> {
    with_hand(context, |frame, hand| {
        let text = match input {
            Free::Keys(KeyboardAction::Press { key }) => {
                hand.press(frame, &key)?;
                format!("pressed {key}")
            }
            Free::Keys(KeyboardAction::Type { text }) => {
                hand.type_text(frame, &text)?;
                format!("typed {} characters", text.chars().count())
            }
        };
        let at = hand.mouse;
        Ok(Output {
            json: json!({"action": text, "mouse": {"x": at.x, "y": at.y}}),
            text,
        })
    })
}
