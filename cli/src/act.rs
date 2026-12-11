//! Commands that act on the page with real mouse and keyboard input. Elements are named by a
//! ref from `stophium snapshot`, or by a CSS selector.

mod effect;
mod fields;
mod find;
mod focus;
mod hand;
mod next;
mod perform;
mod ready;
mod scroll;
#[cfg(test)]
pub(crate) mod tests;

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

use crate::commands::{Context, Output};
use crate::failure::Result;
use crate::input::Button;
use crate::target::{self, Target};
use find::{By, Wanted};
use hand::{Watched, done, freehand, on, with_hand};
use perform::Action;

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
    /// Press a key down and hold it, for later commands too, until `keyup`: a held modifier
    /// goes with the clicks and keys that follow, as Shift does.
    Keydown { key: String },
    /// Let go of a key that `keydown` holds.
    Keyup { key: String },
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
            with_hand(
                context,
                Some((&source, target::find)),
                Watched::Acting,
                |frame, hand, _| perform::drag(frame, hand, &source, &target),
            )
        }
        ActCommand::Find {
            by,
            value,
            action,
            text,
            name,
        } => {
            let action = find::chosen(action, text)?;
            let wanted = Wanted {
                by,
                value: &value,
                name: name.as_deref(),
            };
            with_hand(context, None, Watched::of(&action), |frame, hand, _| {
                find::act(frame, hand, &wanted, &action)
            })
        }
        ActCommand::Press { key }
        | ActCommand::Keyboard {
            action: KeyboardAction::Press { key },
        } => freehand(context, Watched::Acting, |frame, hand| {
            hand.press(frame, &key)?;
            Ok(format!("pressed {key}"))
        }),
        ActCommand::Keydown { key } => held(context, &key, true),
        ActCommand::Keyup { key } => held(context, &key, false),
        ActCommand::Keyboard {
            action: KeyboardAction::Type { text },
        } => freehand(context, Watched::Typing, |frame, hand| {
            hand.type_text(frame, &text)?;
            Ok(format!("typed {} characters", text.chars().count()))
        }),
        ActCommand::Mouse { action } => freehand(context, Watched::Acting, |frame, hand| {
            perform::mouse(frame, hand, action)
        }),
        ActCommand::NextPage => with_hand(context, None, Watched::Not, |frame, hand, _| {
            next::next_page(frame, hand)
        }),
        ActCommand::Scroll {
            direction: Some(direction),
            pixels,
            until_end: false,
            ..
        } => {
            let (dx, dy) = direction.wheel(pixels);
            let wheel = MouseAction::Wheel { dy, dx };
            freehand(context, Watched::Acting, |frame, hand| {
                perform::mouse(frame, hand, wheel)
            })
        }
        ActCommand::Scroll { rounds, .. } => {
            with_hand(context, None, Watched::Not, |frame, hand, _| {
                scroll::until_end(frame, hand, &rounds)
            })
        }
    }
}

/// Holds `key` down, or lets go of it, which by itself does nothing to see.
fn held(context: &Context, key: &str, down: bool) -> Result<Output> {
    freehand(context, Watched::Not, |frame, hand| {
        if down {
            hand.key_down(frame, key)?;
            Ok(format!("holding {key}"))
        } else {
            hand.key_up(frame, key)?;
            Ok(format!("let go of {key}"))
        }
    })
}

impl Direction {
    /// The wheel's turn across and down, in pixels, that scrolls `pixels` this way.
    fn wheel(self, pixels: f64) -> (f64, f64) {
        match self {
            Self::Up => (0.0, -pixels),
            Self::Down => (0.0, pixels),
            Self::Left => (-pixels, 0.0),
            Self::Right => (pixels, 0.0),
        }
    }
}
