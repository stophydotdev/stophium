//! Chrome DevTools Protocol messages.

use std::borrow::Cow;

const REPLACEMENT: &[u8] = br"\ufffd";

/// Replaces each unpaired UTF-16 surrogate escape in `json` with `�`.
///
/// Chromium writes page strings as UTF-16, so text cut through an emoji reaches the wire as a
/// lone `\ud83d`. Strict parsers such as `serde_json` reject the whole message for it. Text with
/// no lone surrogate comes back borrowed, without a copy.
#[must_use]
pub fn mend_surrogates(json: &str) -> Cow<'_, str> {
    let bytes = json.as_bytes();
    let mut mended: Option<Vec<u8>> = None;
    let mut copied = 0;
    let mut at = 0;
    while let Some(offset) = bytes
        .get(at..)
        .and_then(|rest| rest.iter().position(|&b| b == b'\\'))
    {
        at += offset;
        let Some(unit) = escape(bytes, at) else {
            at += 2;
            continue;
        };
        let paired = (0xD800..0xDC00).contains(&unit)
            && escape(bytes, at + 6).is_some_and(|low| (0xDC00..0xE000).contains(&low));
        if paired {
            at += 12;
        } else if (0xD800..0xE000).contains(&unit) {
            let out = mended.get_or_insert_with(|| Vec::with_capacity(bytes.len()));
            out.extend_from_slice(bytes.get(copied..at).unwrap_or_default());
            out.extend_from_slice(REPLACEMENT);
            at += 6;
            copied = at;
        } else {
            at += 6;
        }
    }
    let Some(mut out) = mended else {
        return Cow::Borrowed(json);
    };
    out.extend_from_slice(bytes.get(copied..).unwrap_or_default());
    String::from_utf8(out).map_or(Cow::Borrowed(json), Cow::Owned)
}

/// The code unit of the `\uXXXX` escape starting at `at`, if one starts there.
fn escape(bytes: &[u8], at: usize) -> Option<u32> {
    let [b'\\', b'u', digits @ ..] = bytes.get(at..at + 6)? else {
        return None;
    };
    let digits = std::str::from_utf8(digits).ok()?;
    u32::from_str_radix(digits, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::mend_surrogates;

    #[test]
    fn lone_surrogates_become_replacement_characters_and_pairs_stay() {
        let cases = [
            (r#"{"a":"x\ud800y"}"#, r#"{"a":"x\ufffdy"}"#),
            (r#"{"a":"\udc00"}"#, r#"{"a":"\ufffd"}"#),
            (r#"{"a":"\ud83d\ude00"}"#, r#"{"a":"\ud83d\ude00"}"#),
            (
                r#"{"a":"\ud83d\ud83d\ude00"}"#,
                r#"{"a":"\ufffd\ud83d\ude00"}"#,
            ),
            (r#"{"a":"\\ud800"}"#, r#"{"a":"\\ud800"}"#),
            (r#"{"a":"plain é"}"#, r#"{"a":"plain é"}"#),
        ];
        for (sent, wanted) in cases {
            assert_eq!(mend_surrogates(sent), wanted, "{sent}");
        }
    }

    #[test]
    fn text_without_lone_surrogates_is_not_copied() {
        let text = r#"{"a":"\ud83d\ude00 \n"}"#;
        assert!(matches!(
            mend_surrogates(text),
            std::borrow::Cow::Borrowed(_)
        ));
    }
}
