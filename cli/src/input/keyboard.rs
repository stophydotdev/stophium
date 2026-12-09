//! The keyboard's half of the hand: typing, key combos, keys held between commands and the
//! select-all shortcut.

use serde_json::json;

use super::Hand;
use super::keys::{Key, combo, down, event};
use crate::failure::Result;
use crate::frame::Frame;

impl Hand {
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
                None => insert(frame, character)?,
            }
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
        }
        frame.top_call("Input.dispatchKeyEvent", event(down(key, mask), key, mask))?;
        frame.top_call("Input.dispatchKeyEvent", event("keyUp", key, mask))?;
        for modifier in modifiers.iter().rev() {
            mask &= !modifier.modifier_bit();
            frame.top_call("Input.dispatchKeyEvent", event("keyUp", modifier, mask))?;
        }
        Ok(())
    }
}

/// Inserts `character` at the cursor in one step, as an input method does: one `input` event
/// and no key events.
fn insert(frame: &mut Frame, character: char) -> Result<()> {
    frame.top_call("Input.insertText", json!({"text": character.to_string()}))?;
    Ok(())
}
