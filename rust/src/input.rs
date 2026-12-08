//! Real input: mouse and keyboard events that Chromium treats as the user's own.

use serde_json::json;

use crate::error::{Error, Result};
use crate::page::Page;

/// Keys by name: the DOM `code` and the Windows key code Chromium reports for each.
const NAMED: &[(&str, &str, u16)] = &[
    ("Enter", "Enter", 13),
    ("Tab", "Tab", 9),
    ("Escape", "Escape", 27),
    ("Backspace", "Backspace", 8),
    ("Delete", "Delete", 46),
    ("Insert", "Insert", 45),
    ("Home", "Home", 36),
    ("End", "End", 35),
    ("PageUp", "PageUp", 33),
    ("PageDown", "PageDown", 34),
    ("ArrowLeft", "ArrowLeft", 37),
    ("ArrowUp", "ArrowUp", 38),
    ("ArrowRight", "ArrowRight", 39),
    ("ArrowDown", "ArrowDown", 40),
    ("Shift", "ShiftLeft", 16),
    ("Control", "ControlLeft", 17),
    ("Alt", "AltLeft", 18),
    ("Meta", "MetaLeft", 91),
];

/// The US layout outside the letters: each key's plain and shifted character, `code` and
/// Windows key code.
const US_KEYS: &[(char, char, &str, u16)] = &[
    (' ', ' ', "Space", 32),
    ('0', ')', "Digit0", 48),
    ('1', '!', "Digit1", 49),
    ('2', '@', "Digit2", 50),
    ('3', '#', "Digit3", 51),
    ('4', '$', "Digit4", 52),
    ('5', '%', "Digit5", 53),
    ('6', '^', "Digit6", 54),
    ('7', '&', "Digit7", 55),
    ('8', '*', "Digit8", 56),
    ('9', '(', "Digit9", 57),
    ('`', '~', "Backquote", 192),
    ('-', '_', "Minus", 189),
    ('=', '+', "Equal", 187),
    ('[', '{', "BracketLeft", 219),
    (']', '}', "BracketRight", 221),
    ('\\', '|', "Backslash", 220),
    (';', ':', "Semicolon", 186),
    ('\'', '"', "Quote", 222),
    (',', '<', "Comma", 188),
    ('.', '>', "Period", 190),
    ('/', '?', "Slash", 191),
];

/// The modifier mask bit `Input.dispatchKeyEvent` takes for Shift.
const SHIFT: u8 = 8;

/// One key as `Input.dispatchKeyEvent` describes it.
struct Key {
    name: String,
    code: String,
    virtual_code: u16,
    text: String,
}

impl Key {
    fn named(name: &str) -> Option<Self> {
        let &(key, code, virtual_code) = NAMED.iter().find(|(key, ..)| *key == name)?;
        let text = if key == "Enter" { "\r" } else { "" };
        Some(Self {
            name: key.to_owned(),
            code: code.to_owned(),
            virtual_code,
            text: text.to_owned(),
        })
    }

    /// The key that types `character` on a US keyboard, and whether it needs Shift.
    fn typing(character: char) -> Option<(Self, bool)> {
        let (code, virtual_code, shifted) = if character.is_ascii_alphabetic() {
            let upper = character.to_ascii_uppercase();
            let virtual_code = u16::from(u8::try_from(upper).ok()?);
            (
                format!("Key{upper}"),
                virtual_code,
                character.is_ascii_uppercase(),
            )
        } else {
            let &(plain, _, code, virtual_code) = US_KEYS
                .iter()
                .find(|&&(plain, shifted, ..)| plain == character || shifted == character)?;
            (code.to_owned(), virtual_code, plain != character)
        };
        let key = Self {
            name: character.to_string(),
            code,
            virtual_code,
            text: character.to_string(),
        };
        Some((key, shifted))
    }

    fn from_name(name: &str) -> Option<Self> {
        let mut characters = name.chars();
        match (characters.next(), characters.next()) {
            (Some(character), None) => Self::typing(character).map(|(key, _)| key),
            _ => Self::named(name),
        }
    }

    fn modifier_bit(&self) -> u8 {
        match self.name.as_str() {
            "Alt" => 1,
            "Control" => 2,
            "Meta" => 4,
            "Shift" => SHIFT,
            _ => 0,
        }
    }
}

impl Page<'_> {
    /// Moves the mouse to `x`, `y` in the viewport, in CSS pixels.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is gone.
    pub fn mouse_move(&self, x: f64, y: f64) -> Result<()> {
        self.call(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseMoved", "x": x, "y": y, "button": "none", "buttons": 0}),
        )?;
        self.mouse.set((x, y));
        Ok(())
    }

    /// Moves the mouse to `x`, `y` and clicks the left button there.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is gone.
    pub fn mouse_click(&self, x: f64, y: f64) -> Result<()> {
        self.mouse_move(x, y)?;
        for (kind, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
            self.call(
                "Input.dispatchMouseEvent",
                json!({"type": kind, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": 1}),
            )?;
        }
        Ok(())
    }

    /// Turns the mouse wheel where the mouse is, scrolling whatever is under it by
    /// `delta_x`, `delta_y` CSS pixels. The page scrolls a moment later, not by the time this
    /// returns.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is gone.
    pub fn mouse_wheel(&self, delta_x: f64, delta_y: f64) -> Result<()> {
        let (x, y) = self.mouse.get();
        self.call(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": delta_x, "deltaY": delta_y}),
        )?;
        Ok(())
    }

    /// Types `text` into the focused element one key at a time, pressing Shift for
    /// capitals and symbols as on a US keyboard. `\n` presses Enter; characters that keyboard
    /// lacks are inserted the way an input method would.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is gone.
    pub fn keyboard_type(&self, text: &str) -> Result<()> {
        let shift: Vec<Key> = Key::named("Shift").into_iter().collect();
        for character in text.chars() {
            match Key::typing(character) {
                Some((key, true)) => self.chord(&shift, &key)?,
                Some((key, false)) => self.chord(&[], &key)?,
                None if character == '\n' => self.keyboard_press("Enter")?,
                None => self.keyboard_insert_text(&character.to_string())?,
            }
        }
        Ok(())
    }

    /// Presses and releases a key, holding the modifiers written before it, such as
    /// `Enter`, `ArrowDown`, `a`, `Shift+Tab` or `Control+a`. Modifiers are `Shift`,
    /// `Control`, `Alt` and `Meta`.
    ///
    /// # Errors
    ///
    /// [`Error::Page`] when a key name is unknown.
    pub fn keyboard_press(&self, combo: &str) -> Result<()> {
        let (held, name) = match combo.rsplit_once('+') {
            Some((held, name)) if !name.is_empty() => (held, name),
            _ => ("", combo),
        };
        let unknown = |part: &str| Error::Page(format!("unknown key {part:?} in {combo:?}"));
        let modifiers = held
            .split('+')
            .filter(|part| !part.is_empty())
            .map(|part| {
                Key::named(part)
                    .filter(|key| key.modifier_bit() != 0)
                    .ok_or_else(|| unknown(part))
            })
            .collect::<Result<Vec<_>>>()?;
        let key = Key::from_name(name).ok_or_else(|| unknown(name))?;
        self.chord(&modifiers, &key)
    }

    /// Inserts `text` at the cursor in one step, as pasting or an input method does: one
    /// `input` event and no key events.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the tab is gone.
    pub fn keyboard_insert_text(&self, text: &str) -> Result<()> {
        self.call("Input.insertText", json!({"text": text}))?;
        Ok(())
    }

    fn chord(&self, modifiers: &[Key], key: &Key) -> Result<()> {
        let mut mask = 0;
        for modifier in modifiers {
            mask |= modifier.modifier_bit();
            self.key_event("rawKeyDown", modifier, mask)?;
        }
        let types_text = !key.text.is_empty() && mask & !SHIFT == 0;
        self.key_event(if types_text { "keyDown" } else { "rawKeyDown" }, key, mask)?;
        self.key_event("keyUp", key, mask)?;
        for modifier in modifiers.iter().rev() {
            mask &= !modifier.modifier_bit();
            self.key_event("keyUp", modifier, mask)?;
        }
        Ok(())
    }

    fn key_event(&self, kind: &str, key: &Key, modifiers: u8) -> Result<()> {
        let text = if kind == "keyDown" {
            key.text.as_str()
        } else {
            ""
        };
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": kind,
                "key": key.name,
                "code": key.code,
                "windowsVirtualKeyCode": key.virtual_code,
                "modifiers": modifiers,
                "location": u8::from(key.modifier_bit() != 0),
                "text": text,
                "unmodifiedText": text,
            }),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use crate::Error;
    use crate::testing::{launch, open};

    const LOG: &str = "<input style='position:fixed;left:0;top:0;width:200px;height:40px'>\
        <script>document.body.dataset.log = '';\
        for (const type of ['click', 'keydown']) addEventListener(type, (event) =>\
        document.body.dataset.log += `${type}/${event.isTrusted}/${event.key}/${event.shiftKey} `);\
        </script>";

    #[test]
    fn clicks_and_keys_arrive_as_the_users_own() {
        let browser = launch();
        let page = open(&browser, LOG);
        page.mouse_click(100.0, 20.0).unwrap();
        page.keyboard_type("Hi!").unwrap();
        let value = "document.querySelector('input').value";
        assert_eq!(page.evaluate(value).unwrap(), "Hi!");
        page.keyboard_press("Control+a").unwrap();
        page.keyboard_type("ok é").unwrap();
        page.keyboard_press("Enter").unwrap();
        assert_eq!(page.evaluate(value).unwrap(), "ok é");
        let log = page.evaluate("document.body.dataset.log").unwrap();
        let log = log.as_str().unwrap();
        for expected in [
            "click/true/undefined/false",
            "keydown/true/H/true",
            "keydown/true/!/true",
            "keydown/true/a/false",
            "keydown/true/Enter/false",
        ] {
            assert!(log.contains(expected), "{expected} missing from {log}");
        }
        assert!(matches!(
            page.keyboard_press("Hyper+x"),
            Err(Error::Page(message)) if message.contains("Hyper")
        ));
    }

    #[test]
    fn the_wheel_scrolls_what_is_under_the_mouse() {
        let browser = launch();
        let page = open(&browser, "<div style='height:5000px'>tall</div>");
        page.mouse_move(100.0, 100.0).unwrap();
        page.mouse_wheel(0.0, 600.0).unwrap();
        let scrolled = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(50));
            page.evaluate("scrollY").unwrap().as_f64() > Some(0.0)
        });
        assert!(scrolled);
    }
}
