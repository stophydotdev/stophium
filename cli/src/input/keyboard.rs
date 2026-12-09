//! The keyboard's half of the hand: typing, key combos, keys held between commands and the
//! select-all shortcut.

use std::thread;

use serde_json::json;

use super::Hand;
use super::keys::{Key, combo, down, event};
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
                None => self.insert(frame, character)?,
            }
            let (low, high) = gap_after(character);
            thread::sleep(self.rng.pause(low, high));
        }
        Ok(())
    }

    /// Inserts `character` at the cursor in one step, as an input method does: one `input`
    /// event and no key events.
    fn insert(&mut self, frame: &mut Frame, character: char) -> Result<()> {
        thread::sleep(self.rng.pause(30.0, 90.0));
        frame.top_call("Input.insertText", json!({"text": character.to_string()}))?;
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

    /// The modifier mask of the keys held down.
    pub(crate) fn modifiers(&self) -> u8 {
        let held = self.keys.iter().filter_map(|name| Key::named(name));
        held.fold(0, |mask, key| mask | key.modifier_bit())
    }

    /// Presses the keys of a combo such as `Shift` or `Control+a` down, modifiers first, and
    /// holds them, for later commands too, until [`Hand::key_up`].
    pub(crate) fn key_down(&mut self, frame: &mut Frame, keys: &str) -> Result<()> {
        let (modifiers, pressed) = combo(keys)?;
        for key in modifiers.iter().chain([&pressed]) {
            let mask = self.modifiers() | key.modifier_bit();
            frame.top_call("Input.dispatchKeyEvent", event(down(key, mask), key, mask))?;
            self.keys.push(key.name.clone());
        }
        Ok(())
    }

    /// Lets go of the keys of a combo, the key first and then its modifiers.
    pub(crate) fn key_up(&mut self, frame: &mut Frame, keys: &str) -> Result<()> {
        let (modifiers, pressed) = combo(keys)?;
        for key in [&pressed].into_iter().chain(modifiers.iter().rev()) {
            self.keys.retain(|held| *held != key.name);
            let mask = self.modifiers();
            frame.top_call("Input.dispatchKeyEvent", event("keyUp", key, mask))?;
        }
        Ok(())
    }

    /// Holds the modifiers down in order, presses `key`, and lets go in reverse, each modifier
    /// its own key as on a keyboard. Modifiers held down already stay held.
    fn chord(&mut self, frame: &mut Frame, modifiers: &[Key], key: &Key) -> Result<()> {
        let mut mask = self.modifiers();
        let modifiers: Vec<&Key> = modifiers
            .iter()
            .filter(|modifier| mask & modifier.modifier_bit() == 0)
            .collect();
        for modifier in &modifiers {
            mask |= modifier.modifier_bit();
            frame.top_call(
                "Input.dispatchKeyEvent",
                event("rawKeyDown", modifier, mask),
            )?;
            thread::sleep(self.rng.pause(20.0, 60.0));
        }
        frame.top_call("Input.dispatchKeyEvent", event(down(key, mask), key, mask))?;
        thread::sleep(self.rng.pause(KEY_HOLD_MS.0, KEY_HOLD_MS.1));
        frame.top_call("Input.dispatchKeyEvent", event("keyUp", key, mask))?;
        for modifier in modifiers.iter().rev() {
            thread::sleep(self.rng.pause(10.0, 40.0));
            mask &= !modifier.modifier_bit();
            frame.top_call("Input.dispatchKeyEvent", event("keyUp", modifier, mask))?;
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
