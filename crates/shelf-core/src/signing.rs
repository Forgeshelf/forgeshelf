//! Stored OpenPGP signing keys. Signing itself lives in `shelf-signing`.

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A key to store: both halves ASCII-armored, the secret one protected by
/// the configured passphrase when there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSigningKey {
    pub fingerprint: String,
    pub algorithm: String,
    pub public_key: String,
    pub secret_key: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SigningKey {
    pub id: Uuid,
    pub fingerprint: String,
    pub algorithm: String,
    pub public_key: String,
    pub secret_key: String,
    pub created_at: DateTime<Utc>,
}

/// Never prints the secret key.
impl std::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigningKey")
            .field("id", &self.id)
            .field("fingerprint", &self.fingerprint)
            .field("algorithm", &self.algorithm)
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}
