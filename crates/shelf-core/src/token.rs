//! Read tokens: credentials of apt, dnf and F-Droid clients for private
//! shelves (HTTP Basic, the token as password).
//!
//! Only the SHA-256 of a token is stored; the token is shown once.

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// Prefix of every token: recognizable in configuration files and by
/// secret scanners.
pub const TOKEN_PREFIX: &str = "fsr_";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadToken {
    pub id: Uuid,
    pub name: String,
    pub created_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl ReadToken {
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|at| at > now)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReadToken {
    pub name: String,
    pub created_by: Uuid,
    /// SHA-256 (hex) of the token.
    pub token_hash: String,
    pub expires_at: Option<DateTime<Utc>>,
    /// Shelves it reads; empty: every shelf.
    pub shelf_ids: Vec<Uuid>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_or_expired_tokens_are_inactive() {
        let now = Utc::now();
        let token = ReadToken {
            id: Uuid::nil(),
            name: "ci".into(),
            created_by: Uuid::nil(),
            created_at: now,
            last_used_at: None,
            expires_at: None,
            revoked_at: None,
        };
        assert!(token.is_active(now));
        let expired = ReadToken {
            expires_at: Some(now - chrono::Duration::seconds(1)),
            ..token.clone()
        };
        assert!(!expired.is_active(now));
        let revoked = ReadToken {
            revoked_at: Some(now),
            ..token
        };
        assert!(!revoked.is_active(now));
    }
}
