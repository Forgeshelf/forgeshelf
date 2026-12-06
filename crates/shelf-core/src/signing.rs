//! Stored OpenPGP signing keys. Signing itself lives in `shelf-signing`.

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A key to store: both halves ASCII-armored, the secret one protected by
/// the configured passphrase when there is one.
#[derive(Clone, PartialEq, Eq)]
pub struct NewSigningKey {
    pub fingerprint: String,
    pub algorithm: String,
    pub public_key: String,
    pub secret_key: String,
    /// Kept when re-storing an existing key; now when None.
    pub created_at: Option<DateTime<Utc>>,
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

/// Never prints the secret key.
impl std::fmt::Debug for NewSigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewSigningKey")
            .field("fingerprint", &self.fingerprint)
            .field("algorithm", &self.algorithm)
            .finish_non_exhaustive()
    }
}
