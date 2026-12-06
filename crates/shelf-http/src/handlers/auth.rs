use actix_web::cookie::{Cookie, SameSite};
use actix_web::{HttpRequest, HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::repository::UserRepository;
use shelf_core::user::User;
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::{AuthSettings, AuthUser, DUMMY_HASH, SESSION_COOKIE, verify_password};
use crate::handlers::error::ApiError;
use crate::throttle::LoginThrottle;

#[derive(Deserialize)]
pub struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserView {
    id: Uuid,
    username: String,
    display_name: String,
    role: &'static str,
}

impl From<&User> for UserView {
    fn from(user: &User) -> Self {
        Self {
            id: user.id,
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            role: user.role.as_str(),
        }
    }
}

/// The session itself is in the httpOnly cookie: scripts never see it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    expires_at: DateTime<Utc>,
    user: UserView,
}

/// The session cookie: httpOnly, same-site only, scoped to the API, and
/// `Secure` when the request came over HTTPS (directly or through the
/// trusted proxy).
fn session_cookie(req: &HttpRequest, value: String, max_age: chrono::Duration) -> Cookie<'static> {
    let secure = req.connection_info().scheme() == "https";
    Cookie::build(SESSION_COOKIE, value)
        .path("/api")
        .http_only(true)
        .same_site(SameSite::Strict)
        .secure(secure)
        .max_age(actix_web::cookie::time::Duration::seconds(
            max_age.num_seconds(),
        ))
        .finish()
}

const BAD_CREDENTIALS: &str = "invalid username or password";

/// The client address: the peer, or the address a trusted reverse proxy
/// reports (`FORGESHELF_TRUSTED_PROXY`).
fn client_address(req: &HttpRequest, trust_proxy: bool) -> String {
    let info = req.connection_info();
    let address = if trust_proxy {
        info.realip_remote_addr()
    } else {
        info.peer_addr()
    };
    address.unwrap_or("unknown").to_owned()
}

/// `POST /api/v1/auth/login`: throttled per account and per client address
/// (`429` with `Retry-After` past the limit).
pub async fn login(
    req: HttpRequest,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    throttle: web::Data<LoginThrottle>,
    body: web::Json<LoginRequest>,
) -> Result<HttpResponse, ApiError> {
    let LoginRequest { username, password } = body.into_inner();
    let address = client_address(&req, settings.trust_proxy);
    if let Err(wait) = throttle.check(&username, &address) {
        return Err(ApiError::TooManyRequests(
            "too many failed sign-in attempts, retry later".into(),
            wait.as_secs(),
        ));
    }
    let user = repo.find_user_by_username(username.trim()).await?;

    // Hash on blocking threads: argon2 takes tens of milliseconds by design.
    let hash = user
        .as_ref()
        .map_or_else(|| DUMMY_HASH.clone(), |u| u.password_hash.clone());
    let valid = web::block(move || verify_password(&password, &hash))
        .await
        .map_err(|e| ApiError::Internal(format!("password check: {e}")))?;

    let user = match user {
        Some(user) if valid && !user.is_disabled() => user,
        _ => {
            throttle.record_failure(&username, &address);
            return Err(ApiError::unauthorized(BAD_CREDENTIALS));
        }
    };
    throttle.record_success(&username);
    let (token, expires_at) = settings.issue(user.id)?;
    Ok(HttpResponse::Ok()
        .cookie(session_cookie(&req, token, settings.ttl()))
        .json(LoginResponse {
            expires_at,
            user: UserView::from(&user),
        }))
}

/// `POST /api/v1/auth/logout`: 204, the session cookie is cleared.
pub async fn logout(req: HttpRequest) -> HttpResponse {
    HttpResponse::NoContent()
        .cookie(session_cookie(
            &req,
            String::new(),
            chrono::Duration::zero(),
        ))
        .finish()
}

/// `GET /api/v1/auth/me`
pub async fn me(auth: AuthUser) -> web::Json<UserView> {
    web::Json(UserView::from(&auth.0))
}
