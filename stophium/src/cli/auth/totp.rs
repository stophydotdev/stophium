//! One-time codes from a TOTP secret: RFC 6238 with HMAC-SHA1, as authenticator apps use.

use hmac::{Hmac, KeyInit as _, Mac as _};
use sha1::Sha1;

/// A TOTP secret and how its codes are made.
pub(crate) struct Totp {
    mac: Hmac<Sha1>,
    digits: u32,
    period: u64,
}

impl Totp {
    /// Reads a base32 secret, or an `otpauth://totp/...?secret=...` URI. Errors never echo
    /// the secret.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (secret, digits, period) = match text.strip_prefix("otpauth://totp/") {
            Some(uri) => from_uri(uri.split_once('?').map_or("", |(_, query)| query))?,
            None => (text, 6, 30),
        };
        if !(6..=8).contains(&digits) || period == 0 {
            return Err("a TOTP code has 6 to 8 digits and a period over 0".to_owned());
        }
        let key = base32(&secret.replace("%3D", "")).ok_or("the TOTP secret is not base32")?;
        let mac = Hmac::<Sha1>::new_from_slice(&key).map_err(|_| "the TOTP secret is empty")?;
        Ok(Self {
            mac,
            digits,
            period,
        })
    }

    /// The code for `unix` seconds since 1970.
    pub(crate) fn code(&self, unix: u64) -> String {
        let mut mac = self.mac.clone();
        mac.update(&(unix / self.period).to_be_bytes());
        let hash = mac.finalize().into_bytes();
        let offset = usize::from(hash.last().copied().unwrap_or_default() & 0x0f);
        let window = hash
            .get(offset..offset + 4)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .unwrap_or_default();
        let number = u32::from_be_bytes(window) & 0x7fff_ffff;
        let width = usize::try_from(self.digits).unwrap_or(6);
        format!("{:0width$}", number % 10_u32.pow(self.digits))
    }

    /// Seconds until the code for `unix` stops being valid.
    pub(crate) fn seconds_left(&self, unix: u64) -> u64 {
        self.period - unix % self.period
    }
}

/// The secret, digits and period from an `otpauth://` URI's query.
fn from_uri(query: &str) -> Result<(&str, u32, u64), String> {
    let (mut secret, mut digits, mut period) = ("", 6, 30);
    for (name, value) in query.split('&').filter_map(|pair| pair.split_once('=')) {
        match name.to_ascii_lowercase().as_str() {
            "secret" => secret = value,
            "digits" => digits = value.parse().map_err(|_| "digits is not a number")?,
            "period" => period = value.parse().map_err(|_| "period is not a number")?,
            "algorithm" if !value.eq_ignore_ascii_case("SHA1") => {
                return Err("only SHA1 TOTP secrets are supported".to_owned());
            }
            _ => {}
        }
    }
    Ok((secret, digits, period))
}

/// RFC 4648 base32, any case, ignoring spaces, dashes and padding.
fn base32(text: &str) -> Option<Vec<u8>> {
    let mut bits = 0_u32;
    let mut held = 0;
    let mut bytes = Vec::new();
    for c in text
        .chars()
        .filter(|c| !c.is_whitespace() && !"-=".contains(*c))
    {
        let value = match c.to_ascii_uppercase() {
            letter @ 'A'..='Z' => u32::from(letter) - u32::from('A'),
            digit @ '2'..='7' => u32::from(digit) - u32::from('2') + 26,
            _ => return None,
        };
        bits = (bits << 5 | value) & 0xffff;
        held += 5;
        if held >= 8 {
            held -= 8;
            bytes.push(u8::try_from(bits >> held & 0xff).ok()?);
        }
    }
    (!bytes.is_empty()).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::Totp;

    #[test]
    fn rfc_6238_test_vectors() {
        let uri = "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&issuer=x";
        let totp = Totp::parse(uri).unwrap();
        for (time, code) in [
            (59, "94287082"),
            (1_111_111_109, "07081804"),
            (1_234_567_890, "89005924"),
            (20_000_000_000, "65353130"),
        ] {
            assert_eq!(totp.code(time), code, "at {time}");
        }
        let plain = Totp::parse("gezd gnbv gy3t qojq gezd gnbv gy3t qojq").unwrap();
        assert_eq!(plain.code(59), "287082");
        assert_eq!(plain.seconds_left(59), 1);
    }

    #[test]
    fn bad_secrets_are_refused_without_echoing_them() {
        for text in [
            "s3cret!",
            "otpauth://totp/x?secret=ABC&algorithm=SHA256",
            "",
        ] {
            let error = Totp::parse(text).err().unwrap();
            assert!(!error.contains("s3cret"), "{error}");
        }
    }
}
