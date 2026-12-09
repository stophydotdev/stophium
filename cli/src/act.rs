//! Commands that act on the page with real mouse and keyboard input. Elements are named by a
//! ref from `stophium snapshot`, or by a CSS selector.

mod fields;
mod find;
mod next;
mod perform;
mod ready;
mod scroll;
#[cfg(test)]
pub(crate) mod tests;

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};
use serde_json::json;

use crate::carried::Pointer;
use crate::commands::{Context, Output};
use crate::failure::{Code, Failure, Ran, Result};
use crate::frame::{Frame, Scope};
use crate::input::{Button, Hand};
use crate::target::{self, Target};
use find::{By, Wanted};
use perform::{Action, Detail, perform};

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
    /// Choose options in a <select> by value or label.
    Select {
        target: String,
        #[arg(required = true)]
        values: Vec<String>,
    },
    /// Tick a checkbox, radio or switch.
    Check { target: String },
    /// Untick a checkbox or switch.
    Uncheck { target: String },
    /// Scroll with the mouse wheel where the mouse is, by the nearest whole number of
    /// 100-pixel notches.
    Scroll {
        #[arg(required_unless_present = "until_end")]
        direction: Option<Direction>,
        #[arg(default_value_t = 300.0)]
        pixels: f64,
        /// Scroll down, round after round, until the page stops getting taller.
        #[arg(long, conflicts_with_all = ["direction", "pixels"])]
        until_end: bool,
        #[command(flatten)]
        rounds: scroll::Rounds,
    },
    /// Click the page's next control, a `rel=next` link or a link or button such as Next ›
    /// or Load more, and wait for the page to settle.
    NextPage,
    /// Scroll an element into view.
    Scrollintoview { target: String },
    /// Drag one element onto another with the mouse.
    Drag { source: String, target: String },
    /// Give a file input files, without opening a file picker.
    Upload {
        target: String,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Move, press, release or turn the wheel of the mouse.
    Mouse {
        #[command(subcommand)]
        action: MouseAction,
    },
    /// Type text or press a key in the focused element.
    Keyboard {
        #[command(subcommand)]
        action: KeyboardAction,
    },
    /// Find an element by role, text, label or placeholder, then act on it.
    Find {
        by: By,
        value: String,
        action: FindAction,
        /// The text for fill and type, or the option for select.
        text: Option<String>,
        /// With role: the accessible name must contain this.
        #[arg(long)]
        name: Option<String>,
    },
}

#[derive(Clone, Copy, Subcommand)]
pub(crate) enum MouseAction {
    /// Move to a point in the viewport, in CSS pixels.
    Move { x: f64, y: f64 },
    Down {
        #[arg(default_value = "left")]
        button: Button,
    },
    Up {
        #[arg(default_value = "left")]
        button: Button,
    },
    /// Turn the wheel: positive pixels scroll down and right, in whole 100-pixel notches.
    Wheel {
        dy: f64,
        #[arg(default_value_t = 0.0)]
        dx: f64,
    },
}

#[derive(Subcommand)]
pub(crate) enum KeyboardAction {
    Type { text: String },
    Press { key: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// What `find` does to the element it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum FindAction {
    Click,
    Dblclick,
    Hover,
    Focus,
    Check,
    Uncheck,
    Fill,
    Type,
    Select,
}

pub(crate) fn run(context: &Context, command: ActCommand) -> Result<Output> {
    match command {
        ActCommand::Click { target } => on(context, &target, &Action::Click),
        ActCommand::Dblclick { target } => on(context, &target, &Action::Dblclick),
        ActCommand::Fill { target, text } => on(context, &target, &Action::Fill(text)),
        ActCommand::Type { target, text } => on(context, &target, &Action::Type(text)),
        ActCommand::Hover { target } => on(context, &target, &Action::Hover),
        ActCommand::Focus { target } => on(context, &target, &Action::Focus),
        ActCommand::Select { target, values } => on(context, &target, &Action::Select(values)),
        ActCommand::Check { target } => on(context, &target, &Action::Check),
        ActCommand::Uncheck { target } => on(context, &target, &Action::Uncheck),
        ActCommand::Scrollintoview { target } => on(context, &target, &Action::ScrollIntoView),
        ActCommand::Upload { target, paths } => on(context, &target, &Action::Upload(paths)),
        ActCommand::Drag { source, target } => {
            let (source, target) = (Target::parse(&source)?, Target::parse(&target)?);
            with_hand(context, |frame, hand| {
                perform::drag(frame, hand, &source, &target)
            })
        }
        ActCommand::Find {
            by,
            value,
            action,
            text,
            name,
        } => {
            let action = chosen(action, text)?;
            let wanted = Wanted {
                by,
                value: &value,
                name: name.as_deref(),
            };
            with_hand(context, |frame, hand| found(frame, hand, &wanted, &action))
        }
        ActCommand::Press { key }
        | ActCommand::Keyboard {
            action: KeyboardAction::Press { key },
        } => freehand(context, |frame, hand| {
            hand.press(frame, &key)?;
            Ok(format!("pressed {key}"))
        }),
        ActCommand::Keyboard {
            action: KeyboardAction::Type { text },
        } => freehand(context, |frame, hand| {
            hand.type_text(frame, &text)?;
            Ok(format!("typed {} characters", text.chars().count()))
        }),
        ActCommand::Mouse { action } => {
            freehand(context, |frame, hand| perform::mouse(frame, hand, action))
        }
        ActCommand::NextPage => with_hand(context, next::next_page),
        ActCommand::Scroll {
            direction: Some(direction),
            pixels,
            until_end: false,
            ..
        } => {
            let (dx, dy) = match direction {
                Direction::Up => (0.0, -pixels),
                Direction::Down => (0.0, pixels),
                Direction::Left => (-pixels, 0.0),
                Direction::Right => (pixels, 0.0),
            };
            let wheel = MouseAction::Wheel { dy, dx };
            freehand(context, |frame, hand| perform::mouse(frame, hand, wheel))
        }
        ActCommand::Scroll { rounds, .. } => with_hand(context, |frame, hand| {
            scroll::until_end(frame, hand, &rounds)
        }),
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
    let last = scope.record.carried.mouse.as_ref();
    let last = last.filter(|pointer| pointer.tab == tab);
    let last = last.map(|pointer| (pointer.at, pointer.held));
    let mut hand = Hand::new(&mut scope.frame, last, scope.record.pace)?;
    let intercept = json!({"enabled": true});
    scope
        .frame
        .top_call("Page.setInterceptFileChooserDialog", intercept)?;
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

/// Input that needs no element: `act` says what it did, and the output adds where the mouse is.
fn freehand(
    context: &Context,
    act: impl FnOnce(&mut Frame, &mut Hand) -> Result<String>,
) -> Result<Output> {
    with_hand(context, |frame, hand| {
        let text = act(frame, hand)?;
        let mouse = json!({"x": hand.mouse.x, "y": hand.mouse.y});
        Ok(Output {
            json: json!({"action": text, "mouse": mouse}),
            text,
        })
    })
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

fn chosen(action: FindAction, text: Option<String>) -> Result<Action> {
    let text = || {
        text.ok_or_else(|| {
            let message = "fill, type and select take the text or option after the action";
            Failure::new(Code::Usage, message)
        })
    };
    Ok(match action {
        FindAction::Click => Action::Click,
        FindAction::Dblclick => Action::Dblclick,
        FindAction::Hover => Action::Hover,
        FindAction::Focus => Action::Focus,
        FindAction::Check => Action::Check,
        FindAction::Uncheck => Action::Uncheck,
        FindAction::Fill => Action::Fill(text()?),
        FindAction::Type => Action::Type(text()?),
        FindAction::Select => Action::Select(vec![text()?]),
    })
}

/// Acts on what `find` matched, and names it by a ref the agent can use next.
fn found(
    frame: &mut Frame,
    hand: &mut Hand,
    wanted: &Wanted<'_>,
    action: &Action,
) -> Result<Output> {
    let (element, reference, matches) = find::find(frame, wanted)?;
    let detail = perform(frame, hand, &element, action)?;
    let named = [
        ("ref", reference.to_string().into()),
        ("matches", matches.into()),
    ];
    let mut output = done(action, &element.name, detail.into_iter().chain(named));
    if matches > 1 {
        output.text = format!("{} (first of {matches} matches)", output.text);
    }
    Ok(output)
}
