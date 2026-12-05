//! Read tokens for private shelves: create (the token is shown once),
//! list, revoke.

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::model::GrantLevel;
use shelf_core::repository::ReadTokenRepository;
use shelf_core::token::{NewReadToken, ReadToken};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;

/// Longest validity offered.
const MAX_EXPIRY_DAYS: u32 = 3650;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenView {
    id: Uuid,
    name: String,
    created_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
    expires_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    active: bool,
}

impl From<ReadToken> for TokenView {
    fn from(t: ReadToken) -> Self {
        Self {
            active: t.is_active(Utc::now()),
            id: t.id,
            name: t.name,
            created_at: t.created_at,
            last_used_at: t.last_used_at,
            expires_at: t.expires_at,
            revoked_at: t.revoked_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateRequest {
    name: String,
    /// None: never expires.
    expires_in_days: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedView {
    #[serde(flatten)]
    token: TokenView,
    /// Shown once: only its hash is stored.
    secret: String,
}

async fn require_maintain(auth: &AuthUser, rbac: &Rbac) -> Result<(), ApiError> {
    auth.require(rbac, &[Object::Instance], GrantLevel::Maintain)
        .await
}

/// `GET /api/v1/read-tokens`
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
) -> Result<web::Json<Vec<TokenView>>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    Ok(web::Json(
        repo.list_read_tokens()
            .await?
            .into_iter()
            .map(TokenView::from)
            .collect(),
    ))
}

/// `POST /api/v1/read-tokens`: 201 with the token, shown this once.
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    body: web::Json<CreateRequest>,
) -> Result<HttpResponse, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let body = body.into_inner();
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::bad_request("name must be 1 to 100 characters"));
    }
    let expires_at = match body.expires_in_days {
        Some(0) => return Err(ApiError::bad_request("expiresInDays must be at least 1")),
        Some(days) if days > MAX_EXPIRY_DAYS => {
            return Err(ApiError::bad_request(format!(
                "expiresInDays must be at most {MAX_EXPIRY_DAYS}"
            )));
        }
        Some(days) => Some(Utc::now() + Duration::days(i64::from(days))),
        None => None,
    };
    let secret = crate::tokens::generate();
    let token = repo
        .create_read_token(NewReadToken {
            name,
            created_by: auth.0.id,
            token_hash: crate::tokens::hash(&secret),
            expires_at,
        })
        .await?;
    reload(&rbac, &repo).await?;
    Ok(HttpResponse::Created().json(CreatedView {
        token: token.into(),
        secret,
    }))
}

/// `DELETE /api/v1/read-tokens/{id}`: 204; clients using it lose access.
pub async fn revoke(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    require_maintain(&auth, &rbac).await?;
    repo.revoke_read_token(id.into_inner(), Utc::now()).await?;
    reload(&rbac, &repo).await?;
    Ok(HttpResponse::NoContent().finish())
}

pub(crate) async fn reload(rbac: &Rbac, repo: &SeaOrmRepository) -> Result<(), ApiError> {
    rbac.reload(repo)
        .await
        .map_err(|e| ApiError::Internal(format!("permission reload failed: {e}")))
}
