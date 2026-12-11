//! Commands that act on the page with real mouse and keyboard input. Elements are named by a
//! ref from `stophium snapshot`, or by a CSS selector.

mod effect;
mod fields;
mod find;
mod focus;
mod hand;
mod mouse;
mod next;
mod perform;
mod ready;
mod region;
mod scroll;
#[cfg(test)]
pub(crate) mod tests;

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};
use serde_json::json;

use crate::commands::{Context, Output};
use crate::failure::{Code, Failure, Result};
use crate::input::Button;
use crate::target::{self, Target};
pub(crate) use find::By;
use find::Wanted;
use hand::{Finder, Watched, done, freehand, on, with_hand};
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
    /// Type into a field one key at a time, at the cursor, keeping what is there; with no
    /// target, into the element that has the focus.
    Type {
        #[arg(num_args = 1..=2, required = true, value_name = "[TARGET] TEXT")]
        words: Vec<String>,
    },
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
    /// Scroll with the mouse wheel, by the nearest whole number of 100-pixel notches: over an
    /// element when the first word names one, by ref or CSS selector, else where the mouse is.
    Scroll {
        /// `[TARGET] DIRECTION [PIXELS]`: up, down, left or right, by 300 pixels unless told.
        #[arg(num_args = 0..=3, value_name = "WORDS")]
        words: Vec<String>,
        /// Scroll down, round after round, until the page, or the element named, stops
        /// growing; inside an element, print each line of text it showed.
        #[arg(long)]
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
        ActCommand::Type { mut words } => match (words.pop(), words.pop()) {
            (Some(text), Some(target)) => on(context, &target, &Action::Type(text)),
            (text, _) => typed(context, &text.unwrap_or_default()),
        },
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
                |frame, hand, _| mouse::drag(frame, hand, &source, &target),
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
        } => typed(context, &text),
        ActCommand::Mouse { action } => freehand(context, Watched::Acting, |frame, hand| {
            mouse::by_hand(frame, hand, action)
        }),
        ActCommand::NextPage => with_hand(context, None, Watched::Not, |frame, hand, _| {
            next::next_page(frame, hand)
        }),
        ActCommand::Scroll {
            words,
            until_end,
            rounds,
        } => scrolled(context, &words, until_end, &rounds),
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

/// Scrolls the page where the mouse is, or the element `words` names first, by the direction
/// and pixels after it, or with `until_end` to its end.
fn scrolled(
    context: &Context,
    words: &[String],
    until_end: bool,
    rounds: &scroll::Rounds,
) -> Result<Output> {
    let usage = |message: &str| Failure::new(Code::Usage, message);
    let direction = |word: &String| Direction::from_str(word, true);
    let (target, rest) = match words.split_first() {
        Some((first, rest)) if direction(first).is_err() => (Some(Target::parse(first)?), rest),
        _ => (None, words),
    };
    let find: Finder = target::find;
    let target = target.as_ref().map(|named| (named, find));
    let way = rest.first().map(direction).transpose();
    let way = way.map_err(|_| usage("scroll up, down, left or right"))?;
    let pixels = rest.get(1).map(|pixels| pixels.parse::<f64>()).transpose();
    let pixels = pixels.map_err(|_| usage("the pixels must be a number"))?;
    let (dx, dy) = match way {
        _ if rest.len() > 2 => return Err(usage("scroll takes [target] direction [pixels]")),
        Some(way) if until_end && way != Direction::Down => {
            return Err(usage("--until-end scrolls down: give no other direction"));
        }
        _ if until_end => {
            return with_hand(
                context,
                target,
                Watched::Not,
                |frame, hand, found| match found {
                    Some(element) => region::to_end(frame, hand, &element, rounds),
                    None => scroll::until_end(frame, hand, rounds),
                },
            );
        }
        None => return Err(usage("give a direction: up, down, left or right")),
        Some(way) => way.wheel(pixels.unwrap_or(300.0)),
    };
    with_hand(context, target, Watched::Acting, |frame, hand, found| {
        let done = match found {
            Some(element) => region::wheel(frame, hand, &element, (dx, dy))?,
            None => mouse::by_hand(frame, hand, MouseAction::Wheel { dy, dx })?,
        };
        let mouse = json!({"x": hand.mouse.x, "y": hand.mouse.y});
        Ok(Output::new("ok", json!({"action": done, "mouse": mouse})))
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

/// The element `find` would act on: the first in page order that shows the text `value`, or
/// has the role `value`, with `name` in its name.
pub(crate) fn locate(
    frame: &mut crate::frame::Frame,
    by: By,
    value: &str,
    name: Option<&str>,
) -> Result<target::Element> {
    let wanted = Wanted { by, value, name };
    let (node, _) = find::find(frame, &wanted)?;
    Ok(find::element(frame, &node)?.0)
}

/// Types `text` into the element that has the focus.
fn typed(context: &Context, text: &str) -> Result<Output> {
    freehand(context, Watched::Typing, |frame, hand| {
        hand.type_text(frame, text)?;
        Ok(format!("typed {} characters", text.chars().count()))
    })
}
