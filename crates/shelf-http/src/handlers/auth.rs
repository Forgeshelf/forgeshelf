use actix_web::web;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::repository::UserRepository;
use shelf_core::user::User;
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::{AuthSettings, AuthUser, DUMMY_HASH, verify_password};
use crate::handlers::error::ApiError;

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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    token: String,
    expires_at: DateTime<Utc>,
    user: UserView,
}

const BAD_CREDENTIALS: &str = "invalid username or password";

/// `POST /api/v1/auth/login`
pub async fn login(
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    body: web::Json<LoginRequest>,
) -> Result<web::Json<LoginResponse>, ApiError> {
    let LoginRequest { username, password } = body.into_inner();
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
        _ => return Err(ApiError::unauthorized(BAD_CREDENTIALS)),
    };
    let (token, expires_at) = settings.issue(user.id)?;
    Ok(web::Json(LoginResponse {
        token,
        expires_at,
        user: UserView::from(&user),
    }))
}

/// `GET /api/v1/auth/me`
pub async fn me(auth: AuthUser) -> web::Json<UserView> {
    web::Json(UserView::from(&auth.0))
}
