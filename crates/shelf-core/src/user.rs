use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::model::Role;

/// A user account of the administration UI and API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    /// Argon2id PHC string.
    pub password_hash: String,
    pub role: Role,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub disabled_at: Option<DateTime<Utc>>,
    /// The identity provider of an external account, and its subject there.
    pub external: Option<ExternalIdentity>,
    /// The role was set by hand: provider rules leave it alone.
    pub role_pinned: bool,
    /// Sessions carry it: bumping it ends every session of the account.
    pub session_epoch: i64,
}

/// Who an external account is at its provider: never matched by user name
/// or email, only by this pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalIdentity {
    /// `oidc`, `github`…
    pub provider: String,
    /// The provider's stable subject (`sub`, numeric id…).
    pub subject: String,
}

impl User {
    /// External accounts have no password: local sign-in is refused.
    pub fn has_password(&self) -> bool {
        !self.password_hash.is_empty()
    }

    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled_at.is_some()
    }
}

/// Input of `UserRepository::create`.
#[derive(Debug, Clone)]
pub struct NewUser {
    pub username: String,
    pub display_name: String,
    pub password_hash: String,
    pub role: Role,
}

/// Input of `UserRepository::update_user`: the editable fields.
#[derive(Debug, Clone)]
pub struct UserUpdate {
    pub display_name: String,
    pub role: Role,
    pub disabled: bool,
    /// A new password (Argon2id PHC string); None keeps the current one.
    pub password_hash: Option<String>,
    /// Pins the role against provider rules; None keeps the current state.
    pub role_pinned: Option<bool>,
    /// The new password is refused (`Conflict`) if the account has an
    /// external identity by the time it is written.
    pub local_password_only: bool,
}

/// Input of `UserRepository::create_external_user`.
#[derive(Debug, Clone)]
pub struct NewExternalUser {
    pub username: String,
    pub display_name: String,
    pub role: Role,
    pub identity: ExternalIdentity,
}
