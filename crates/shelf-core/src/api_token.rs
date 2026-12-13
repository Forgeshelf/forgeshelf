//! API tokens: credentials of automation (CI, Ansible, GitOps) for the
//! `/api/v1` endpoints, sent as `Authorization: Bearer fsa_…`.
//!
//! A token carries a scope: the grants it may use. What it may do at a given
//! call is the intersection of that scope and its creator's grants at that
//! moment. Only the SHA-256 of a token is stored; the token is shown once.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::access::Object;
use crate::model::GrantLevel;

/// Prefix of every API token: tells it apart from a session JWT, and makes
/// it recognizable by secret scanners.
pub const API_TOKEN_PREFIX: &str = "fsa_";

/// One grant of a token's scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ApiScope {
    pub object: Object,
    pub level: GrantLevel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiToken {
    pub id: Uuid,
    pub name: String,
    pub created_by: Uuid,
    pub scopes: Vec<ApiScope>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl ApiToken {
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|at| at > now)
    }

    /// Whether the scope holds `level` on one of `objects` (the object of a
    /// request and its parents, as `AuthUser::require` gets them).
    pub fn covers(&self, objects: &[Object], level: GrantLevel) -> bool {
        self.scopes
            .iter()
            .any(|s| objects.contains(&s.object) && s.level.implied().contains(&level))
    }

    /// Whether the scope gives administration of the whole instance: the
    /// only scope that reaches accounts, grants and tokens.
    pub fn administers_instance(&self) -> bool {
        self.covers(&[Object::Instance], GrantLevel::Admin)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewApiToken {
    pub name: String,
    pub created_by: Uuid,
    /// SHA-256 (hex) of the token.
    pub token_hash: String,
    pub scopes: Vec<ApiScope>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(scopes: Vec<ApiScope>) -> ApiToken {
        ApiToken {
            id: Uuid::nil(),
            name: "ci".into(),
            created_by: Uuid::nil(),
            scopes,
            created_at: Utc::now(),
            last_used_at: None,
            expires_at: None,
            revoked_at: None,
        }
    }

    #[test]
    fn revoked_or_expired_tokens_are_inactive() {
        let now = Utc::now();
        let t = token(vec![]);
        assert!(t.is_active(now));
        let expired = ApiToken {
            expires_at: Some(now - chrono::Duration::seconds(1)),
            ..t.clone()
        };
        assert!(!expired.is_active(now));
        let revoked = ApiToken {
            revoked_at: Some(now),
            ..t
        };
        assert!(!revoked.is_active(now));
    }

    #[test]
    fn scopes_cover_their_object_at_their_level_and_below() {
        let (source, other) = (Uuid::now_v7(), Uuid::now_v7());
        let t = token(vec![
            ApiScope {
                object: Object::Instance,
                level: GrantLevel::Read,
            },
            ApiScope {
                object: Object::Source(source),
                level: GrantLevel::Maintain,
            },
        ]);
        let on = |id| [Object::Source(id), Object::Instance];
        assert!(t.covers(&on(other), GrantLevel::Read), "instance read");
        assert!(!t.covers(&on(other), GrantLevel::Maintain));
        assert!(t.covers(&on(source), GrantLevel::Maintain));
        assert!(!t.covers(&on(source), GrantLevel::Admin));
        assert!(!t.administers_instance());
        let admin = token(vec![ApiScope {
            object: Object::Instance,
            level: GrantLevel::Admin,
        }]);
        assert!(admin.administers_instance());
        assert!(admin.covers(&on(source), GrantLevel::Maintain));
    }
}
