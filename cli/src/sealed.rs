//! Files that can hold secrets: sealed with XChaCha20-Poly1305 when a key is available, and
//! always written readable by their owner only.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead as _, Payload};
use chacha20poly1305::{KeyInit as _, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};

use crate::failure::{Code, Failure, Result};

/// Holds the key as 64 hex characters, for machines without an OS keychain.
const KEY_VAR: &str = "STOPHIUM_KEY";

/// Marks a sealed file. A file without it is read as plain JSON.
const FORMAT: &str = "stophium.sealed.v1";

/// A 256-bit key.
pub(crate) struct Key([u8; 32]);

impl Key {
    pub(crate) fn from_hex(hex: &str) -> Option<Self> {
        let digits: Vec<u8> = hex
            .trim()
            .chars()
            .map(|digit| {
                digit
                    .to_digit(16)
                    .and_then(|value| u8::try_from(value).ok())
            })
            .collect::<Option<_>>()?;
        let mut key = [0; 32];
        let (pairs, []) = digits.as_chunks::<2>() else {
            return None;
        };
        if pairs.len() != key.len() {
            return None;
        }
        for (byte, [high, low]) in key.iter_mut().zip(pairs) {
            *byte = high << 4 | low;
        }
        Some(Self(key))
    }
}

/// The key named by `STOPHIUM_KEY`, or `None` when it is not set.
pub(crate) fn key() -> Result<Option<Key>> {
    let Some(hex) = std::env::var_os(KEY_VAR).filter(|hex| !hex.is_empty()) else {
        return Ok(None);
    };
    hex.to_str()
        .and_then(Key::from_hex)
        .map(Some)
        .ok_or_else(|| Failure::new(Code::NoKey, format!("{KEY_VAR} is not 64 hex characters")))
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    sealed: String,
    nonce: String,
    data: String,
}

/// Encrypts `plain` into a sealed file's bytes. `purpose` is authenticated too, so a file
/// sealed for one purpose never opens as another.
pub(crate) fn seal(key: &Key, purpose: &str, plain: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; 24];
    getrandom::fill(&mut nonce)
        .map_err(|error| Failure::new(Code::Io, format!("random nonce: {error}")))?;
    let payload = Payload {
        msg: plain,
        aad: purpose.as_bytes(),
    };
    let data = XChaCha20Poly1305::new(&key.0.into())
        .encrypt(&XNonce::from(nonce), payload)
        .map_err(|_| Failure::new(Code::Io, "encryption failed"))?;
    let envelope = Envelope {
        sealed: FORMAT.to_owned(),
        nonce: STANDARD.encode(nonce),
        data: STANDARD.encode(data),
    };
    serde_json::to_vec(&envelope).map_err(|error| Failure::new(Code::Io, error.to_string()))
}

pub(crate) fn is_sealed(bytes: &[u8]) -> bool {
    envelope(bytes).is_some()
}

/// The plaintext of a file's bytes: decrypted when sealed, else the bytes as they are.
pub(crate) fn unseal(key: Option<&Key>, purpose: &str, bytes: Vec<u8>) -> Result<Vec<u8>> {
    let Some(envelope) = envelope(&bytes) else {
        return Ok(bytes);
    };
    let key =
        key.ok_or_else(|| Failure::new(Code::NoKey, "the file is sealed and no key is set"))?;
    let damaged = || Failure::new(Code::WrongKey, "the file is damaged");
    let nonce: [u8; 24] = STANDARD
        .decode(envelope.nonce)
        .ok()
        .and_then(|nonce| nonce.try_into().ok())
        .ok_or_else(damaged)?;
    let data = STANDARD.decode(envelope.data).map_err(|_| damaged())?;
    let payload = Payload {
        msg: &data,
        aad: purpose.as_bytes(),
    };
    XChaCha20Poly1305::new(&key.0.into())
        .decrypt(&XNonce::from(nonce), payload)
        .map_err(|_| Failure::new(Code::WrongKey, "the key does not open the file"))
}

fn envelope(bytes: &[u8]) -> Option<Envelope> {
    serde_json::from_slice::<Envelope>(bytes)
        .ok()
        .filter(|envelope| envelope.sealed == FORMAT)
}

/// Writes through a temporary file made with mode 0600, so the file is never readable by
/// others and a reader never sees half of it.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let failed = |error: io::Error| Failure::new(Code::Io, format!("{}: {error}", path.display()));
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    match fs::remove_file(&partial) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(failed(error)),
        Ok(()) | Err(_) => {}
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| fs::rename(&partial, path))
        .map_err(failed)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::{Key, is_sealed, seal, unseal, write_private};
    use crate::failure::Code;

    const HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    #[test]
    fn keys_are_exactly_64_hex_characters() {
        let key = Key::from_hex(HEX).unwrap();
        assert_eq!(key.0[1], 1);
        assert_eq!(key.0[31], 0x1f);
        assert!(Key::from_hex(&HEX.to_uppercase()).is_some());
        assert!(Key::from_hex(HEX.get(2..).unwrap()).is_none());
        assert!(Key::from_hex(&format!("{HEX}00")).is_none());
        assert!(Key::from_hex(&HEX.replace('a', "g")).is_none());
    }

    #[test]
    fn sealed_bytes_open_only_with_their_key_and_purpose() {
        let key = Key::from_hex(HEX).unwrap();
        let sealed = seal(&key, "state", b"token=abc").unwrap();
        assert!(is_sealed(&sealed));
        assert!(!String::from_utf8_lossy(&sealed).contains("token"));
        assert_eq!(
            unseal(Some(&key), "state", sealed.clone()).unwrap(),
            b"token=abc"
        );
        let other = Key::from_hex(&HEX.replace('0', "f")).unwrap();
        let wrong = |with, purpose| {
            unseal(Some(with), purpose, sealed.clone())
                .unwrap_err()
                .code
        };
        assert_eq!(wrong(&other, "state"), Code::WrongKey);
        assert_eq!(wrong(&key, "auth"), Code::WrongKey);
        assert_eq!(
            unseal(None, "state", sealed.clone()).unwrap_err().code,
            Code::NoKey
        );
        assert_eq!(unseal(None, "state", b"{}".to_vec()).unwrap(), b"{}");
    }

    #[test]
    fn private_files_are_mode_0600_even_when_replacing_a_wider_file() {
        let path = std::env::temp_dir().join(format!(
            "stophium-sealed-{:016x}",
            crate::identity::random_seed()
        ));
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, b"new").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        std::fs::remove_file(path).unwrap();
    }
}
