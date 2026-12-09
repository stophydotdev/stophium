//! The keyboard's half of the hand: typing, key combos and the select-all shortcut.

use std::thread;

use serde_json::{Value, json};

use super::Hand;
use super::keys::{Key, SHIFT, combo};
use super::pace::{KEY_HOLD_MS, TO_KEYBOARD_MS};
use crate::failure::Result;
use crate::frame::Frame;

impl Hand {
    /// Rests as long as a person takes to move a hand from the mouse to the keyboard.
    pub(crate) fn reach_for_keyboard(&mut self) {
        thread::sleep(self.rng.pause(TO_KEYBOARD_MS.0, TO_KEYBOARD_MS.1));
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

    /// Selects everything in the focused field with the platform's shortcut: Meta+a on a
    /// Mac, where Control+a moves to the start of the line, and Control+a elsewhere.
    pub(crate) fn select_all(&mut self, frame: &mut Frame, mac: bool) -> Result<()> {
        let (modifiers, mut key) = combo(if mac { "Meta+a" } else { "Control+a" })?;
        key.commands = &["selectAll"];
        self.chord(frame, &modifiers, &key)
    }

    /// Inserts `text` at the cursor in one step, as pasting does: one `input` event and no
    /// key events.
    pub(crate) fn insert(&mut self, frame: &mut Frame, text: &str) -> Result<()> {
        thread::sleep(self.rng.pause(30.0, 90.0));
        frame.top_call("Input.insertText", json!({"text": text}))?;
        Ok(())
    }

    /// Holds the modifiers down in order, presses `key`, and lets go in reverse, each modifier
    /// its own key as on a keyboard.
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
        thread::sleep(self.rng.pause(KEY_HOLD_MS.0, KEY_HOLD_MS.1));
        frame.top_call("Input.dispatchKeyEvent", key_event("keyUp", key, mask))?;
        for modifier in modifiers.iter().rev() {
            thread::sleep(self.rng.pause(10.0, 40.0));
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

/// One `Input.dispatchKeyEvent` for `key` with the `modifiers` mask held.
fn key_event(kind: &str, key: &Key, modifiers: u8) -> Value {
    let text = if kind == "keyDown" {
        key.text.as_str()
    } else {
        ""
    };
    let commands: &[&str] = if kind == "keyUp" { &[] } else { key.commands };
    json!({
        "type": kind,
        "key": key.name,
        "code": key.code,
        "windowsVirtualKeyCode": key.virtual_code,
        "modifiers": modifiers,
        "location": u8::from(key.modifier_bit() != 0),
        "text": text,
        "unmodifiedText": text,
        "commands": commands,
    })
}
