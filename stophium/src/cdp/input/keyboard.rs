use serde_json::json;

use super::Hand;
use super::keys::{Key, combo, down, event};
use crate::cdp::Call;
use crate::cdp::frame::Frame;
use crate::failure::Result;

const KEY: &str = "Input.dispatchKeyEvent";

impl Hand {
    pub(crate) fn type_text(&mut self, frame: &mut Frame, text: &str) -> Result<()> {
        let mut calls = Vec::new();
        self.typing(&mut calls, text)?;
        frame.top_calls(calls)
    }

    /// Replaces the text in the focused field: selects it all with the platform's shortcut,
    /// Meta+a on a Mac, where Control+a moves to the start of the line, and Control+a
    /// elsewhere; then inserts `text` in one piece, as a paste or autofill does, with the
    /// `beforeinput` and `input` events that brings, or presses Delete for none. Everything
    /// goes out together.
    pub(crate) fn replace(&mut self, frame: &mut Frame, mac: bool, text: &str) -> Result<()> {
        let (modifiers, mut key) = combo(if mac { "Meta+a" } else { "Control+a" })?;
        key.commands = &["selectAll"];
        let mut calls = Vec::new();
        self.chord(&mut calls, &modifiers, &key);
        if text.is_empty() {
            let (none, delete) = combo("Delete")?;
            self.chord(&mut calls, &none, &delete);
        } else {
            calls.push(("Input.insertText", json!({"text": text})));
        }
        frame.top_calls(calls)
    }

    fn typing(&self, calls: &mut Vec<Call>, text: &str) -> Result<()> {
        let shift: Vec<Key> = Key::named("Shift").into_iter().collect();
        let enter = combo("Enter")?;
        for character in text.chars() {
            match Key::typing(character) {
                Some((key, true)) => self.chord(calls, &shift, &key),
                Some((key, false)) => self.chord(calls, &[], &key),
                None if character == '\n' => self.chord(calls, &enter.0, &enter.1),
                None => calls.push(("Input.insertText", json!({"text": character.to_string()}))),
            }
        }
        Ok(())
    }

    pub(crate) fn press(&mut self, frame: &mut Frame, keys: &str) -> Result<()> {
        let (modifiers, key) = combo(keys)?;
        let mut calls = Vec::new();
        self.chord(&mut calls, &modifiers, &key);
        frame.top_calls(calls)
    }

    pub(crate) fn modifiers(&self) -> u8 {
        let held = self.keys.iter().filter_map(|name| Key::named(name));
        held.fold(0, |mask, key| mask | key.modifier_bit())
    }

    pub(crate) fn key_down(&mut self, frame: &mut Frame, keys: &str) -> Result<()> {
        let (modifiers, pressed) = combo(keys)?;
        let mut calls = Vec::new();
        for key in modifiers.iter().chain([&pressed]) {
            let mask = self.modifiers() | key.modifier_bit();
            calls.push((KEY, event(down(key, mask), key, mask)));
            self.keys.push(key.name.clone());
        }
        frame.top_calls(calls)
    }

    pub(crate) fn key_up(&mut self, frame: &mut Frame, keys: &str) -> Result<()> {
        let (modifiers, pressed) = combo(keys)?;
        let mut calls = Vec::new();
        for key in [&pressed].into_iter().chain(modifiers.iter().rev()) {
            self.keys.retain(|held| *held != key.name);
            let mask = self.modifiers();
            calls.push((KEY, event("keyUp", key, mask)));
        }
        frame.top_calls(calls)
    }

    fn chord(&self, calls: &mut Vec<Call>, modifiers: &[Key], key: &Key) {
        let mut mask = self.modifiers();
        let modifiers: Vec<&Key> = modifiers
            .iter()
            .filter(|modifier| mask & modifier.modifier_bit() == 0)
            .collect();
        for modifier in &modifiers {
            mask |= modifier.modifier_bit();
            calls.push((KEY, event("rawKeyDown", modifier, mask)));
        }
        calls.push((KEY, event(down(key, mask), key, mask)));
        calls.push((KEY, event("keyUp", key, mask)));
        for modifier in modifiers.iter().rev() {
            mask &= !modifier.modifier_bit();
            calls.push((KEY, event("keyUp", modifier, mask)));
        }
    }
}
