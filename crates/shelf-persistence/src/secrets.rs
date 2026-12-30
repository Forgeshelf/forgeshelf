//! Secrets sealed at rest with AES-256-GCM.
//!
//! A sealed value reads `v1:<key id>:<base64url(nonce ‖ ciphertext)>`. The
//! key id is derived from the key, so that a value names the key it needs
//! and keys can be rotated: the current key seals, older ones only open.

use aes_gcm::aead::{Aead, Generate, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const VERSION: &str = "v1";
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;

struct SecretKey {
    id: String,
    cipher: Aes256Gcm,
}

impl SecretKey {
    fn parse(encoded: &str) -> Result<Self, String> {
        let bytes = STANDARD
            .decode(encoded.trim())
            .ok()
            .map(Zeroizing::new)
            .filter(|b| b.len() == KEY_LEN)
            .ok_or_else(|| {
                format!(
                    "a secrets key must be {KEY_LEN} bytes in base64 \
                     (generate one with: openssl rand -base64 {KEY_LEN})"
                )
            })?;
        let digest = Sha256::new()
            .chain_update(b"forgeshelf secrets key id\0")
            .chain_update(bytes.as_slice())
            .finalize();
        let id = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
        let cipher = Aes256Gcm::new_from_slice(&bytes).expect("32-byte key");
        Ok(Self { id, cipher })
    }
}

/// Why a sealed value does not open.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    #[error("sealed with key {0}, which is not configured")]
    UnknownKey(String),
    #[error("not a sealed value, or damaged")]
    Malformed,
    #[error("does not decrypt with key {0}: damaged, or moved from another record")]
    Rejected(String),
}

/// The key that seals, and the older keys that still open.
pub struct Keyring {
    current: SecretKey,
    previous: Vec<SecretKey>,
}

impl std::fmt::Debug for Keyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keyring")
            .field("current", &self.current.id)
            .field(
                "previous",
                &self.previous.iter().map(|k| &k.id).collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl Keyring {
    /// `current` and `previous` are base64-encoded 32-byte keys.
    pub fn new(current: &str, previous: &[&str]) -> Result<Self, String> {
        let current = SecretKey::parse(current)?;
        let previous = previous
            .iter()
            .map(|k| SecretKey::parse(k))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|k| k.id != current.id)
            .collect();
        Ok(Self { current, previous })
    }

    pub fn current_id(&self) -> &str {
        &self.current.id
    }

    /// `plaintext` sealed with the current key, bound to `aad`.
    pub fn seal(&self, plaintext: &[u8], aad: &[u8]) -> String {
        let nonce = Nonce::generate();
        let ciphertext = self
            .current
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .expect("AES-GCM seals any short message");
        let mut raw = nonce.to_vec();
        raw.extend_from_slice(&ciphertext);
        format!(
            "{VERSION}:{}:{}",
            self.current.id,
            URL_SAFE_NO_PAD.encode(raw)
        )
    }

    /// The plaintext of `sealed`, which must have been sealed with `aad`.
    pub fn open(&self, sealed: &str, aad: &[u8]) -> Result<Vec<u8>, OpenError> {
        let (id, raw) = parse(sealed)?;
        let key = std::iter::once(&self.current)
            .chain(&self.previous)
            .find(|k| k.id == id)
            .ok_or_else(|| OpenError::UnknownKey(id.to_owned()))?;
        let (nonce, ciphertext) = raw.split_at(NONCE_LEN);
        let nonce = Nonce::try_from(nonce).map_err(|_| OpenError::Malformed)?;
        key.cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: ciphertext,
                    aad,
                },
            )
            .map_err(|_| OpenError::Rejected(id.to_owned()))
    }

    /// Whether `sealed` should be sealed again with the current key.
    pub fn is_stale(&self, sealed: &str) -> bool {
        key_id(sealed) != Some(self.current.id.as_str())
    }
}

/// The id of the key `sealed` needs.
pub fn key_id(sealed: &str) -> Option<&str> {
    parse(sealed).ok().map(|(id, _)| id)
}

fn parse(sealed: &str) -> Result<(&str, Vec<u8>), OpenError> {
    let mut parts = sealed.splitn(3, ':');
    let (Some(VERSION), Some(id), Some(data)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(OpenError::Malformed);
    };
    let raw = URL_SAFE_NO_PAD
        .decode(data)
        .ok()
        .filter(|r| r.len() > NONCE_LEN)
        .ok_or(OpenError::Malformed)?;
    Ok((id, raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    const B: &str = "Hx4dHBsaGRgXFhUUExIREA8ODQwLCgkIBwYFBAMCAQA=";

    #[test]
    fn sealed_values_open_with_the_same_aad_only() {
        let ring = Keyring::new(A, &[]).unwrap();
        let sealed = ring.seal(b"hunter2", b"row-1");
        assert!(sealed.starts_with(&format!("v1:{}:", ring.current_id())));
        assert!(!sealed.contains("hunter2"));
        assert_eq!(ring.open(&sealed, b"row-1").unwrap(), b"hunter2");
        assert!(matches!(
            ring.open(&sealed, b"row-2"),
            Err(OpenError::Rejected(_))
        ));
    }

    #[test]
    fn every_seal_takes_a_new_nonce() {
        let ring = Keyring::new(A, &[]).unwrap();
        assert_ne!(ring.seal(b"x", b""), ring.seal(b"x", b""));
    }

    #[test]
    fn previous_keys_open_but_never_seal() {
        let old = Keyring::new(A, &[]).unwrap();
        let sealed = old.seal(b"s", b"");
        let rotated = Keyring::new(B, &[A]).unwrap();
        assert_eq!(rotated.open(&sealed, b"").unwrap(), b"s");
        assert!(rotated.is_stale(&sealed));
        let resealed = rotated.seal(b"s", b"");
        assert!(!rotated.is_stale(&resealed));
        assert_eq!(key_id(&resealed), Some(rotated.current_id()));
        assert_ne!(old.current_id(), rotated.current_id());
    }

    #[test]
    fn a_missing_key_is_named() {
        let sealed = Keyring::new(A, &[]).unwrap().seal(b"s", b"");
        let other = Keyring::new(B, &[]).unwrap();
        let id = key_id(&sealed).unwrap().to_owned();
        assert_eq!(other.open(&sealed, b""), Err(OpenError::UnknownKey(id)));
    }

    #[test]
    fn damaged_values_are_rejected() {
        let ring = Keyring::new(A, &[]).unwrap();
        let sealed = ring.seal(b"s", b"");
        assert_eq!(ring.open("plain", b""), Err(OpenError::Malformed));
        assert_eq!(
            ring.open(&format!("v2{}", &sealed[2..]), b""),
            Err(OpenError::Malformed)
        );
        let mut flipped = sealed.into_bytes();
        let last = flipped.len() - 2;
        flipped[last] = if flipped[last] == b'A' { b'B' } else { b'A' };
        assert!(
            ring.open(std::str::from_utf8(&flipped).unwrap(), b"")
                .is_err()
        );
    }

    #[test]
    fn keys_must_be_32_bytes_of_base64() {
        assert!(Keyring::new("short", &[]).is_err());
        assert!(Keyring::new(&STANDARD.encode([0u8; 16]), &[]).is_err());
        assert!(Keyring::new(A, &["nope"]).is_err());
        assert!(Keyring::new(&format!(" {A}\n"), &[]).is_ok());
    }

    #[test]
    fn debug_output_shows_key_ids_only() {
        let ring = Keyring::new(A, &[B]).unwrap();
        let shown = format!("{ring:?}");
        assert!(shown.contains(ring.current_id()));
        assert!(!shown.contains(A) && !shown.contains(B));
    }
}
