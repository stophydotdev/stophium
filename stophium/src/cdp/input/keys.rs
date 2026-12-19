//! Keys as `Input.dispatchKeyEvent` describes them on a US keyboard, and combos of them such
//! as `Control+a`.

use serde_json::{Value, json};

use crate::failure::{Code, Failure, Result};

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
    ("Space", "Space", 32),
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
#[derive(Debug)]
pub(super) struct Key {
    pub(super) name: String,
    code: String,
    virtual_code: u16,
    pub(super) text: String,
    /// Editing commands Chromium runs as the key goes down. A browser's own key bindings run
    /// them for a real key, and CDP input skips those bindings.
    pub(super) commands: &'static [&'static str],
}

impl Key {
    pub(super) fn named(name: &str) -> Option<Self> {
        let &(key, code, virtual_code) = NAMED
            .iter()
            .find(|(key, ..)| key.eq_ignore_ascii_case(name))?;
        let text = match key {
            "Enter" => "\r",
            "Space" => " ",
            _ => "",
        };
        let shown = if key == "Space" { " " } else { key };
        Some(Self::new(shown, code.to_owned(), virtual_code, text))
    }

    fn new(name: &str, code: String, virtual_code: u16, text: &str) -> Self {
        let (name, text) = (name.to_owned(), text.to_owned());
        Self {
            name,
            code,
            virtual_code,
            text,
            commands: &[],
        }
    }

    /// The key that types `character` on a US keyboard, and whether it needs Shift.
    pub(super) fn typing(character: char) -> Option<(Self, bool)> {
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
        let text = character.to_string();
        Some((Self::new(&text, code, virtual_code, &text), shifted))
    }

    pub(super) fn modifier_bit(&self) -> u8 {
        match self.name.as_str() {
            "Alt" => 1,
            "Control" => 2,
            "Meta" => 4,
            "Shift" => SHIFT,
            _ => 0,
        }
    }
}

/// Reads a combo such as `Enter`, `a`, `Shift+Tab` or `Control+a` into its held modifiers and
/// the key pressed with them. A letter pressed with Shift held is the capital, as on a keyboard.
pub(super) fn combo(text: &str) -> Result<(Vec<Key>, Key)> {
    let (held, name) = match text.rsplit_once('+') {
        Some((held, name)) if !name.is_empty() => (held, name),
        _ => ("", text),
    };
    let unknown = |part: &str| {
        let hint = "use names like Enter, Tab, ArrowDown, a or Control+a";
        Failure::new(
            Code::Usage,
            format!("unknown key {part:?} in {text:?}: {hint}"),
        )
    };
    let mut modifiers = held
        .split('+')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let modifier = Key::named(part).filter(|key| key.modifier_bit() != 0);
            modifier.ok_or_else(|| unknown(part))
        })
        .collect::<Result<Vec<_>>>()?;
    let shift_held = modifiers.iter().any(|key| key.modifier_bit() == SHIFT);
    let mut characters = name.chars();
    let pressed = match (characters.next(), characters.next()) {
        (Some(letter), None) if shift_held && letter.is_ascii_lowercase() => {
            Key::typing(letter.to_ascii_uppercase())
        }
        (Some(character), None) => Key::typing(character),
        _ => Key::named(name).map(|key| (key, false)),
    };
    let (key, needs_shift) = pressed.ok_or_else(|| unknown(name))?;
    if needs_shift && !shift_held {
        modifiers.extend(Key::named("Shift"));
    }
    Ok((modifiers, key))
}

/// The event `key` sends as it goes down with the `modifiers` mask held: `keyDown` when it
/// types text, which every modifier but Shift stops.
pub(super) fn down(key: &Key, modifiers: u8) -> &'static str {
    if !key.text.is_empty() && modifiers & !SHIFT == 0 {
        "keyDown"
    } else {
        "rawKeyDown"
    }
}

/// One `Input.dispatchKeyEvent` for `key` with the `modifiers` mask held.
pub(super) fn event(kind: &str, key: &Key, modifiers: u8) -> Value {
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

#[cfg(test)]
mod tests {
    use super::{Key, combo};
    use crate::failure::Code;

    #[test]
    fn combos_name_their_keys_and_modifiers() {
        let (modifiers, tab) = combo("Control+Shift+Tab").unwrap();
        let bits: Vec<u8> = modifiers.iter().map(Key::modifier_bit).collect();
        assert_eq!((bits, tab.code.as_str()), (vec![2, 8], "Tab"));
        let (shift, plus) = combo("+").unwrap();
        assert_eq!(shift.len(), 1, "+ is Shift and =");
        assert_eq!((plus.code.as_str(), plus.text.as_str()), ("Equal", "+"));
        assert_eq!(combo("enter").unwrap().1.text, "\r");
        assert_eq!(combo("Hyper+x").unwrap_err().code, Code::Usage);
        let (held, capital) = combo("Shift+a").unwrap();
        assert_eq!((held.len(), capital.text.as_str()), (1, "A"));
        let (added, bang) = combo("!").unwrap();
        assert_eq!((added[0].modifier_bit(), bang.text.as_str()), (8, "!"));
        let (slash, shifted) = Key::typing('?').unwrap();
        assert_eq!((slash.code.as_str(), shifted), ("Slash", true));
        assert!(Key::typing('é').is_none());
    }
}
