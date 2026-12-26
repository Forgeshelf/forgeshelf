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
use shelf_core::api_token::{API_TOKEN_PREFIX, ApiToken};
use shelf_core::model::GrantLevel;
use shelf_core::repository::{ApiTokenRepository, UserRepository};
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
    /// `FORGESHELF_PUBLIC_URL` is `https://`: cookies are `Secure` whatever
    /// scheme the proxy in front reports.
    pub public_https: bool,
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
            public_https: false,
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
        self.issue_with(user, self.ttl_for(user))
    }

    /// Issue a session token for `user`, with the full lifetime.
    pub fn issue(&self, user: &User) -> Result<(String, DateTime<Utc>), ApiError> {
        self.issue_with(user, self.ttl)
    }

    fn issue_with(&self, user: &User, ttl: Duration) -> Result<(String, DateTime<Utc>), ApiError> {
        let now = Utc::now();
        let expires_at = now + ttl;
        let claims = Claims {
            sub: user.id.to_string(),
            iat: now.timestamp(),
            exp: expires_at.timestamp(),
            epoch: user.session_epoch,
        };
        let token = encode(&Header::new(Algorithm::HS256), &claims, &self.encoding)
            .map_err(|e| ApiError::Internal(format!("jwt encode: {e}")))?;
        Ok((token, expires_at))
    }

    /// When a valid session token expires.
    pub fn expiry(&self, token: &str) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(self.claims(token)?.exp, 0)
    }

    /// The user id and session epoch of a valid, unexpired token.
    pub fn verify(&self, token: &str) -> Option<(Uuid, i64)> {
        let claims = self.claims(token)?;
        Some((Uuid::parse_str(&claims.sub).ok()?, claims.epoch))
    }

    fn claims(&self, token: &str) -> Option<Claims> {
        let validation = Validation::new(Algorithm::HS256);
        decode::<Claims>(token, &self.decoding, &validation)
            .ok()
            .map(|data| data.claims)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    iat: i64,
    exp: i64,
    /// `User::session_epoch` at issue; tokens from before it existed carry 0.
    #[serde(default)]
    epoch: i64,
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

/// The signed-in user of the request: the session cookie (web front),
/// `Authorization: Bearer <jwt>` (API clients), or `Authorization: Bearer
/// fsa_…` (an API token, the second field). Disabled or deleted accounts
/// are rejected, and so are the tokens they created.
#[derive(Debug, Clone)]
pub struct AuthUser(pub User, pub Option<ApiToken>);

impl AuthUser {
    pub fn subject(&self) -> Subject {
        Subject::User(self.0.id)
    }

    /// The API token behind the request, if any.
    pub fn token(&self) -> Option<&ApiToken> {
        self.1.as_ref()
    }

    /// Who acts, for the logs: `alice`, or `alice (token "ci-ansible")`.
    pub fn actor(&self) -> String {
        match &self.1 {
            Some(token) => format!("{} (token {:?})", self.0.username, token.name),
            None => self.0.username.clone(),
        }
    }

    /// Allow the request when the user is an instance admin, or holds
    /// `level` on any of `objects` (e.g. the source itself or the whole
    /// instance). Otherwise 403, whether the object exists or not.
    ///
    /// Through an API token, the token's scope must also hold `level` on
    /// one of `objects`, whatever the account: an admin's token is limited
    /// to its scope too.
    pub async fn require(
        &self,
        rbac: &Rbac,
        objects: &[Object],
        level: GrantLevel,
    ) -> Result<(), ApiError> {
        if let Some(token) = &self.1
            && !token.covers(objects, level)
        {
            return Err(ApiError::forbidden());
        }
        self.require_account(rbac, objects, level).await
    }

    /// Whether `require` would allow the request: for filtering lists.
    pub async fn can(&self, rbac: &Rbac, objects: &[Object], level: GrantLevel) -> bool {
        self.require(rbac, objects, level).await.is_ok()
    }

    /// Refuse an API token unless its scope administers the whole
    /// instance: tokens reach no token, account or grant management
    /// otherwise, whatever their creator may do.
    pub fn require_management(&self) -> Result<(), ApiError> {
        match &self.1 {
            Some(token) if !token.administers_instance() => Err(ApiError::forbidden()),
            _ => Ok(()),
        }
    }

    /// Refuse any API token: for what only a signed-in person may do.
    pub fn require_session(&self) -> Result<(), ApiError> {
        match self.1 {
            Some(_) => Err(ApiError::forbidden()),
            None => Ok(()),
        }
    }

    /// Whether the account itself, ignoring any token scope, holds `level`
    /// on one of `objects`.
    pub async fn require_account(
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
        // API tokens come as a bearer only: one in the cookie is no session.
        let api_token = bearer
            .as_deref()
            .filter(|t| t.starts_with(API_TOKEN_PREFIX))
            .map(str::to_owned);
        let token = match (bearer, cookie) {
            (Some(bearer), _) => Ok(Some(bearer)),
            (None, Some(_)) if !csrf_ok => Err(ApiError::forbidden()),
            (None, cookie) => Ok(cookie.filter(|c| !c.starts_with(API_TOKEN_PREFIX))),
        };

        let address = settings
            .as_ref()
            .map(|s| crate::handlers::auth::client_address(req, s.trust_proxy))
            .unwrap_or_default();
        let throttle = req
            .app_data::<web::Data<crate::throttle::LoginThrottle>>()
            .cloned();

        Box::pin(async move {
            let (Some(settings), Some(repo)) = (settings, repo) else {
                return Err(ApiError::Internal("auth is not configured".into()));
            };
            let token = token?;
            if let Some(secret) = api_token {
                return api_token_user(
                    &repo,
                    &secret,
                    &address,
                    throttle.as_ref().map(|t| t.get_ref()),
                )
                .await;
            }
            let (user_id, epoch) = token
                .as_deref()
                .and_then(|t| settings.verify(t))
                .ok_or_else(|| ApiError::unauthorized("authentication required"))?;
            let user = repo
                .find_user(user_id)
                .await?
                .filter(|u| !u.is_disabled() && u.session_epoch == epoch)
                .ok_or_else(|| ApiError::unauthorized("authentication required"))?;
            Ok(AuthUser(user, None))
        })
    }
}

/// `last_used_at` of an API token is written at most this often.
const TOUCH_EVERY_SECS: i64 = 60;

/// The account behind an API token, with the token. An unknown, revoked or
/// expired token, or one whose creator is disabled, is a 401 that counts
/// against the client address only: no account is locked by it.
async fn api_token_user(
    repo: &SeaOrmRepository,
    secret: &str,
    address: &str,
    throttle: Option<&crate::throttle::LoginThrottle>,
) -> Result<AuthUser, ApiError> {
    let now = Utc::now();
    // Only failures are throttled: a valid token always gets through, even
    // from an address that sent wrong ones.
    let refused = || {
        if let Some(throttle) = throttle {
            if let Err(wait) = throttle.check_api_token(address) {
                return ApiError::TooManyRequests(
                    "too many failed authentication attempts, retry later".into(),
                    wait.as_secs(),
                );
            }
            throttle.record_api_token_failure(address);
        }
        ApiError::unauthorized("authentication required")
    };
    let Some(token) = repo
        .find_api_token_by_hash(&crate::tokens::hash(secret))
        .await?
        .filter(|t| t.is_active(now))
    else {
        return Err(refused());
    };
    let Some(user) = repo
        .find_user(token.created_by)
        .await?
        .filter(|u| !u.is_disabled())
    else {
        return Err(refused());
    };
    if token
        .last_used_at
        .is_none_or(|at| now - at >= Duration::seconds(TOUCH_EVERY_SECS))
    {
        // Best effort: a busy database must not fail the call.
        if let Err(e) = repo.touch_api_token(token.id, now).await {
            log::warn!("recording the use of API token {} failed: {e}", token.id);
        }
    }
    Ok(AuthUser(user, Some(token)))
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

    fn user(epoch: i64) -> User {
        User {
            id: Uuid::now_v7(),
            username: "alice".into(),
            display_name: "Alice".into(),
            password_hash: String::new(),
            role: shelf_core::model::Role::User,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            disabled_at: None,
            external: None,
            role_pinned: false,
            session_epoch: epoch,
        }
    }

    #[test]
    fn tokens_round_trip_and_reject_tampering() {
        let settings = AuthSettings::new(SECRET, 1).unwrap();
        let alice = user(3);
        let (token, expires_at) = settings.issue(&alice).unwrap();
        assert!(expires_at > Utc::now());
        assert_eq!(settings.verify(&token), Some((alice.id, 3)));

        let other = AuthSettings::new("another-secret-another-secret-xx", 1).unwrap();
        assert_eq!(other.verify(&token), None);
        assert_eq!(settings.verify("garbage"), None);
    }

    #[test]
    fn tokens_without_an_epoch_carry_zero() {
        let settings = AuthSettings::new(SECRET, 1).unwrap();
        #[derive(Serialize)]
        struct Old {
            sub: String,
            iat: i64,
            exp: i64,
        }
        let id = Uuid::now_v7();
        let old = Old {
            sub: id.to_string(),
            iat: Utc::now().timestamp(),
            exp: (Utc::now() + Duration::hours(1)).timestamp(),
        };
        let token = encode(
            &Header::new(Algorithm::HS256),
            &old,
            &EncodingKey::from_secret(SECRET.as_bytes()).unwrap(),
        )
        .unwrap();
        assert_eq!(settings.verify(&token), Some((id, 0)));
    }

    #[test]
    fn expired_tokens_are_rejected() {
        // -2h is past the 60 s validation leeway.
        let settings = AuthSettings::new(SECRET, -2).unwrap();
        let (token, _) = settings.issue(&user(0)).unwrap();
        assert_eq!(settings.verify(&token), None);
    }
}
