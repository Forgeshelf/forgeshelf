//! Password hashing (argon2id), session tokens (JWT HS256) and the
//! `AuthUser` extractor.

use std::future::Future;
use std::pin::Pin;
use std::sync::LazyLock;

use actix_web::{FromRequest, HttpRequest, dev::Payload, web};
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use shelf_core::access::{Object, Subject};
use shelf_core::model::GrantLevel;
use shelf_core::repository::UserRepository;
use shelf_core::user::User;
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::handlers::error::ApiError;
use crate::rbac::Rbac;

/// Signing settings for session tokens.
pub struct AuthSettings {
    encoding: EncodingKey,
    decoding: DecodingKey,
    ttl: Duration,
    /// Take the client address from the reverse proxy's headers (login
    /// throttling).
    pub trust_proxy: bool,
    /// Only administrators sign in with a password (`FORGESHELF_LOCAL_LOGIN`).
    pub local_login_admins_only: bool,
    /// Session lifetime of accounts linked to an identity provider.
    pub external_ttl: Duration,
    /// Read tokens of such accounts expire within this many days.
    pub external_token_max_days: u32,
}

impl AuthSettings {
    pub fn new(secret: &str, ttl_hours: i64) -> Result<Self, String> {
        let bytes = secret.as_bytes();
        Ok(Self {
            encoding: EncodingKey::from_secret(bytes).map_err(|e| format!("JWT_SECRET: {e}"))?,
            decoding: DecodingKey::from_secret(bytes).map_err(|e| format!("JWT_SECRET: {e}"))?,
            ttl: Duration::hours(ttl_hours),
            trust_proxy: false,
            local_login_admins_only: false,
            external_ttl: Duration::hours(8),
            external_token_max_days: 90,
        })
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Session lifetime of `user`: shorter for accounts from a provider,
    /// whose removal there does not reach Forgeshelf.
    pub fn ttl_for(&self, user: &User) -> Duration {
        if user.external.is_some() {
            self.external_ttl.min(self.ttl)
        } else {
            self.ttl
        }
    }

    /// Issue a session token for `user`, with its lifetime.
    pub fn issue_for(&self, user: &User) -> Result<(String, DateTime<Utc>), ApiError> {
        self.issue_with(user.id, self.ttl_for(user))
    }

    /// Issue a session token for `user_id`.
    pub fn issue(&self, user_id: Uuid) -> Result<(String, DateTime<Utc>), ApiError> {
        self.issue_with(user_id, self.ttl)
    }

    fn issue_with(
        &self,
        user_id: Uuid,
        ttl: Duration,
    ) -> Result<(String, DateTime<Utc>), ApiError> {
        let now = Utc::now();
        let expires_at = now + ttl;
        let claims = Claims {
            sub: user_id.to_string(),
            iat: now.timestamp(),
            exp: expires_at.timestamp(),
        };
        let token = encode(&Header::new(Algorithm::HS256), &claims, &self.encoding)
            .map_err(|e| ApiError::Internal(format!("jwt encode: {e}")))?;
        Ok((token, expires_at))
    }

    /// The user id of a valid, unexpired token.
    /// When a valid session token expires.
    pub fn expiry(&self, token: &str) -> Option<DateTime<Utc>> {
        let validation = Validation::new(Algorithm::HS256);
        let data = decode::<Claims>(token, &self.decoding, &validation).ok()?;
        DateTime::from_timestamp(data.claims.exp, 0)
    }

    pub fn verify(&self, token: &str) -> Option<Uuid> {
        let validation = Validation::new(Algorithm::HS256);
        let data = decode::<Claims>(token, &self.decoding, &validation).ok()?;
        Uuid::parse_str(&data.claims.sub).ok()
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    iat: i64,
    exp: i64,
}

pub fn hash_password(password: &str) -> Result<String, ApiError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|e| ApiError::Internal(format!("password hash: {e}")))
}

pub fn verify_password(password: &str, phc: &str) -> bool {
    let Ok(hash) = PasswordHash::new(phc) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &hash)
        .is_ok()
}

/// Hash verified when the username is unknown, so a login attempt takes the
/// same time whether the account exists or not.
pub static DUMMY_HASH: LazyLock<String> =
    LazyLock::new(|| hash_password("forgeshelf-timing-equalizer").expect("argon2 with defaults"));

/// Name of the httpOnly session cookie set at sign-in.
pub const SESSION_COOKIE: &str = "forgeshelf_session";
/// Header the web front sends with every request. Required on state-changing
/// requests authenticated by the cookie: a cross-site page cannot add it
/// without passing CORS, so a forged form or link is refused.
pub const CSRF_HEADER: &str = "x-forgeshelf-csrf";

/// The signed-in user of the request: the session cookie (web front), or
/// `Authorization: Bearer <jwt>` (API clients). Disabled or deleted
/// accounts are rejected.
#[derive(Debug, Clone)]
pub struct AuthUser(pub User);

impl AuthUser {
    pub fn subject(&self) -> Subject {
        Subject::User(self.0.id)
    }

    /// Allow the request when the user is an instance admin, or holds
    /// `level` on any of `objects` (e.g. the source itself or the whole
    /// instance). Otherwise 403, whether the object exists or not.
    pub async fn require(
        &self,
        rbac: &Rbac,
        objects: &[Object],
        level: GrantLevel,
    ) -> Result<(), ApiError> {
        if self.0.is_admin() {
            return Ok(());
        }
        for object in objects {
            if rbac.allows(self.subject(), *object, level).await {
                return Ok(());
            }
        }
        Err(ApiError::forbidden())
    }
}

impl FromRequest for AuthUser {
    type Error = ApiError;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let settings = req.app_data::<web::Data<AuthSettings>>().cloned();
        let repo = req.app_data::<web::Data<SeaOrmRepository>>().cloned();
        let bearer = bearer_token(req);
        let cookie = req.cookie(SESSION_COOKIE).map(|c| c.value().to_owned());
        // Safe methods change nothing: only the others need the CSRF header.
        let csrf_ok = req.method().is_safe() || req.headers().contains_key(CSRF_HEADER);
        let token = match (bearer, cookie) {
            (Some(bearer), _) => Ok(Some(bearer)),
            (None, Some(_)) if !csrf_ok => Err(ApiError::forbidden()),
            (None, cookie) => Ok(cookie),
        };

        Box::pin(async move {
            let (Some(settings), Some(repo)) = (settings, repo) else {
                return Err(ApiError::Internal("auth is not configured".into()));
            };
            let token = token?;
            let user_id = token
                .as_deref()
                .and_then(|t| settings.verify(t))
                .ok_or_else(|| ApiError::unauthorized("authentication required"))?;
            let user = repo
                .find_user(user_id)
                .await?
                .filter(|u| !u.is_disabled())
                .ok_or_else(|| ApiError::unauthorized("authentication required"))?;
            Ok(AuthUser(user))
        })
    }
}

/// The session token of a request: bearer, else cookie.
pub fn session_token(req: &HttpRequest) -> Option<String> {
    bearer_token(req).or_else(|| req.cookie(SESSION_COOKIE).map(|c| c.value().to_owned()))
}

fn bearer_token(req: &HttpRequest) -> Option<String> {
    req.headers()
        .get("Authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn passwords_hash_and_verify() {
        let hash = hash_password("correct horse").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("correct horse", &hash));
        assert!(!verify_password("wrong", &hash));
        assert!(!verify_password("correct horse", "not a phc string"));
    }

    #[test]
    fn tokens_round_trip_and_reject_tampering() {
        let settings = AuthSettings::new(SECRET, 1).unwrap();
        let id = Uuid::now_v7();
        let (token, expires_at) = settings.issue(id).unwrap();
        assert!(expires_at > Utc::now());
        assert_eq!(settings.verify(&token), Some(id));

        let other = AuthSettings::new("another-secret-another-secret-xx", 1).unwrap();
        assert_eq!(other.verify(&token), None);
        assert_eq!(settings.verify("garbage"), None);
    }

    #[test]
    fn expired_tokens_are_rejected() {
        // -2h is past the 60 s validation leeway.
        let settings = AuthSettings::new(SECRET, -2).unwrap();
        let (token, _) = settings.issue(Uuid::now_v7()).unwrap();
        assert_eq!(settings.verify(&token), None);
    }
}
