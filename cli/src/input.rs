//! Real input: trusted mouse and keyboard events, paced like a person's. [`pace`] holds the
//! numbers to tune.

mod keys;
mod pace;

use std::thread;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::failure::Result;
use crate::frame::Frame;
use keys::{Key, SHIFT, combo};
use pace::Rng;

/// A point in the frame's viewport, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

impl Button {
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
        }
    }

    fn bit(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
        }
    }
}

/// The mouse and keyboard for one command. Events go through `Input.dispatchMouseEvent` and
/// `Input.dispatchKeyEvent` on the tab, so the page sees them as trusted, like a person's.
/// Points are in the tab's viewport.
pub(crate) struct Hand {
    /// Where the mouse is now. Saved in the session so the next command starts here.
    pub(crate) mouse: Point,
    /// The button held down, which stays held between commands until `mouse up`.
    pub(crate) held: Option<Button>,
    rng: Rng,
}

impl Hand {
    /// A hand whose mouse is where the last command left it, holding what it held, or
    /// somewhere in the frame when no command moved it on this tab.
    pub(crate) fn new(frame: &mut Frame, last: Option<(Point, Option<Button>)>) -> Result<Self> {
        let mut rng = Rng::new();
        let (mouse, held) = if let Some(last) = last {
            last
        } else {
            let viewport = frame.viewport()?;
            let start = Point {
                x: viewport.width.min(2_000.0) * rng.between(0.3, 0.7),
                y: viewport.height.min(2_000.0) * rng.between(0.5, 0.9),
            };
            (frame.in_tab(start)?, None)
        };
        Ok(Self { mouse, held, rng })
    }

    /// Moves the mouse to `to` along a curved path.
    pub(crate) fn move_to(&mut self, frame: &mut Frame, to: Point) -> Result<()> {
        for (point, pause) in pace::path(self.mouse, to, &mut self.rng) {
            thread::sleep(pause);
            let button = self.held.map_or("none", Button::name);
            let buttons = self.held.map_or(0, Button::bit);
            mouse_event(
                frame,
                json!({"type": "mouseMoved", "x": point.x, "y": point.y, "button": button, "buttons": buttons}),
            )?;
            self.mouse = point;
        }
        Ok(())
    }

    /// Rests a moment, then clicks where the mouse is `count` times: twice is a double click.
    pub(crate) fn clicks(&mut self, frame: &mut Frame, count: u8) -> Result<()> {
        thread::sleep(self.rng.pause(40.0, 110.0));
        for click in 1..=count {
            self.press_and_release(frame, click)?;
        }
        Ok(())
    }

    /// One press and release of the left button; the `count`th in a row pauses first.
    fn press_and_release(&mut self, frame: &mut Frame, count: u8) -> Result<()> {
        if count > 1 {
            thread::sleep(self.rng.pause(70.0, 130.0));
        }
        self.down(frame, Button::Left, count)?;
        thread::sleep(self.rng.pause(45.0, 110.0));
        self.up(frame, Button::Left, count)
    }

    pub(crate) fn down(&mut self, frame: &mut Frame, button: Button, count: u8) -> Result<()> {
        self.held = Some(button);
        mouse_event(frame, self.button_event("mousePressed", button, count))
    }

    pub(crate) fn up(&mut self, frame: &mut Frame, button: Button, count: u8) -> Result<()> {
        self.held = None;
        mouse_event(frame, self.button_event("mouseReleased", button, count))
    }

    fn button_event(&self, kind: &str, button: Button, count: u8) -> Value {
        json!({
            "type": kind,
            "x": self.mouse.x,
            "y": self.mouse.y,
            "button": button.name(),
            "buttons": self.held.map_or(0, Button::bit),
            "clickCount": count,
        })
    }

    /// Turns the wheel where the mouse is, in notches of at most 100 pixels.
    pub(crate) fn wheel(&mut self, frame: &mut Frame, delta_x: f64, delta_y: f64) -> Result<()> {
        let notches = (1..=50_u32)
            .find(|notches| f64::from(*notches) * 100.0 >= delta_x.abs().max(delta_y.abs()))
            .unwrap_or(50);
        for _ in 0..notches {
            let (x, y) = (self.mouse.x, self.mouse.y);
            let (step_x, step_y) = (delta_x / f64::from(notches), delta_y / f64::from(notches));
            mouse_event(
                frame,
                json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": step_x, "deltaY": step_y}),
            )?;
            thread::sleep(self.rng.pause(30.0, 90.0));
        }
        Ok(())
    }

    /// Types `text` into the focused element one key at a time, with Shift for capitals and
    /// symbols. `\n` presses Enter; characters a US keyboard lacks are inserted as an input
    /// method would.
    pub(crate) fn type_text(&mut self, frame: &mut Frame, text: &str) -> Result<()> {
        let shift: Vec<Key> = Key::named("Shift").into_iter().collect();
        for character in text.chars() {
            match Key::typing(character) {
                Some((key, true)) => self.chord(frame, &shift, &key)?,
                Some((key, false)) => self.chord(frame, &[], &key)?,
                None if character == '\n' => self.press(frame, "Enter")?,
                None => self.insert(frame, &character.to_string())?,
            }
            let (low, high) = gap_after(character);
            thread::sleep(self.rng.pause(low, high));
        }
        Ok(())
    }

    /// Presses a key with the modifiers written before it, such as `Enter` or `Control+a`.
    pub(crate) fn press(&mut self, frame: &mut Frame, keys: &str) -> Result<()> {
        let (modifiers, key) = combo(keys)?;
        self.chord(frame, &modifiers, &key)
    }

    /// Selects everything in the focused field, whatever the platform's shortcut for it is.
    pub(crate) fn select_all(&mut self, frame: &mut Frame) -> Result<()> {
        let (modifiers, key) = combo("Control+a")?;
        let mask = modifiers
            .iter()
            .map(Key::modifier_bit)
            .fold(0, |mask, bit| mask | bit);
        let mut down = key_event("rawKeyDown", &key, mask);
        if let Some(fields) = down.as_object_mut() {
            fields.insert("commands".to_owned(), json!(["selectAll"]));
        }
        frame.top_call("Input.dispatchKeyEvent", down)?;
        thread::sleep(self.rng.pause(20.0, 70.0));
        frame.top_call("Input.dispatchKeyEvent", key_event("keyUp", &key, mask))?;
        Ok(())
    }

    /// Inserts `text` at the cursor in one step, as pasting does: one `input` event and no
    /// key events.
    pub(crate) fn insert(&mut self, frame: &mut Frame, text: &str) -> Result<()> {
        thread::sleep(self.rng.pause(30.0, 90.0));
        frame.top_call("Input.insertText", json!({"text": text}))?;
        Ok(())
    }

    fn chord(&mut self, frame: &mut Frame, modifiers: &[Key], key: &Key) -> Result<()> {
        let mut mask = 0;
        for modifier in modifiers {
            mask |= modifier.modifier_bit();
            frame.top_call(
                "Input.dispatchKeyEvent",
                key_event("rawKeyDown", modifier, mask),
            )?;
            thread::sleep(self.rng.pause(20.0, 60.0));
        }
        let types_text = !key.text.is_empty() && mask & !SHIFT == 0;
        let kind = if types_text { "keyDown" } else { "rawKeyDown" };
        frame.top_call("Input.dispatchKeyEvent", key_event(kind, key, mask))?;
        thread::sleep(self.rng.pause(20.0, 70.0));
        frame.top_call("Input.dispatchKeyEvent", key_event("keyUp", key, mask))?;
        for modifier in modifiers.iter().rev() {
            mask &= !modifier.modifier_bit();
            frame.top_call("Input.dispatchKeyEvent", key_event("keyUp", modifier, mask))?;
        }
        Ok(())
    }
}

/// The pause after typing `character`, in milliseconds: longer between words.
fn gap_after(character: char) -> (f64, f64) {
    if character == ' ' {
        (60.0, 220.0)
    } else {
        (35.0, 140.0)
    }
}

fn mouse_event(frame: &mut Frame, event: Value) -> Result<()> {
    frame.top_call("Input.dispatchMouseEvent", event)?;
    Ok(())
}

/// One `Input.dispatchKeyEvent` for `key` with the `modifiers` mask held.
fn key_event(kind: &str, key: &Key, modifiers: u8) -> Value {
    let text = if kind == "keyDown" {
        key.text.as_str()
    } else {
        ""
    };
    json!({
        "type": kind,
        "key": key.name,
        "code": key.code,
        "windowsVirtualKeyCode": key.virtual_code,
        "modifiers": modifiers,
        "location": u8::from(key.modifier_bit() != 0),
        "text": text,
        "unmodifiedText": text,
    })
}
