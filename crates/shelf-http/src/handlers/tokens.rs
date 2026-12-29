//! Read tokens for private shelves: create (the token is shown once),
//! list, revoke.

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::model::GrantLevel;
use shelf_core::repository::{ReadTokenRepository, ShelfRepository};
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
    /// Shelves it reads, with `scope` `shelves`.
    shelf_ids: Vec<Uuid>,
    /// `all` (every shelf), `shelves` (`shelf_ids`) or `none`: the shelves
    /// it was given were deleted since.
    scope: &'static str,
}

impl TokenView {
    fn new(t: ReadToken, shelf_ids: Vec<Uuid>, everything: bool) -> Self {
        Self {
            scope: if everything {
                "all"
            } else if shelf_ids.is_empty() {
                "none"
            } else {
                "shelves"
            },
            shelf_ids,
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
    /// Shelves it reads; absent or empty: every shelf.
    #[serde(default)]
    shelf_ids: Vec<Uuid>,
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
    auth.require_management()?;
    auth.require(rbac, &[Object::Instance], GrantLevel::Maintain)
        .await
}

/// Instance administrators see and revoke every read token; maintainers
/// only their own.
async fn sees_every_token(auth: &AuthUser, rbac: &Rbac) -> bool {
    auth.require(rbac, &[Object::Instance], GrantLevel::Admin)
        .await
        .is_ok()
}

/// `GET /api/v1/read-tokens`: the caller's tokens, every token for an
/// instance administrator.
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
) -> Result<web::Json<Vec<TokenView>>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let everyone = sees_every_token(&auth, &rbac).await;
    let mut scopes = repo.read_token_shelves().await?;
    // Tokens reading every shelf hold an instance grant.
    let everything: std::collections::HashSet<Uuid> =
        shelf_core::repository::AccessRepository::list_grants(&**repo)
            .await?
            .into_iter()
            .filter_map(|g| match (g.subject, g.object) {
                (shelf_core::access::Subject::Token(id), Object::Instance) => Some(id),
                _ => None,
            })
            .collect();
    Ok(web::Json(
        repo.list_read_tokens()
            .await?
            .into_iter()
            .filter(|t| everyone || t.created_by == auth.0.id)
            .map(|t| {
                let shelves = scopes.remove(&t.id).unwrap_or_default();
                let all = everything.contains(&t.id);
                TokenView::new(t, shelves, all)
            })
            .collect(),
    ))
}

/// `POST /api/v1/read-tokens`: 201 with the token, shown this once.
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<crate::auth::AuthSettings>,
    body: web::Json<CreateRequest>,
) -> Result<HttpResponse, ApiError> {
    require_maintain(&auth, &rbac).await?;
    // A read token would outlive the API token that made it.
    auth.require_session()?;
    let body = body.into_inner();
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::bad_request("name must be 1 to 100 characters"));
    }
    // Package clients outlive the session: tokens of accounts from a
    // provider must expire, since removal there does not reach us.
    let max = settings.external_token_max_days;
    if auth.0.external.is_some() && body.expires_in_days.is_none_or(|d| d > max) {
        return Err(ApiError::bad_request(format!(
            "accounts from an identity provider create tokens expiring within {max} days"
        )));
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
    let shelves: Vec<Uuid> = repo.list_shelves().await?.iter().map(|s| s.id).collect();
    if let Some(bad) = body.shelf_ids.iter().find(|id| !shelves.contains(id)) {
        return Err(ApiError::bad_request(format!("unknown shelf {bad}")));
    }
    let secret = crate::tokens::generate();
    let token = repo
        .create_read_token(NewReadToken {
            name,
            created_by: auth.0.id,
            token_hash: crate::tokens::hash(&secret),
            expires_at,
            shelf_ids: body.shelf_ids.clone(),
        })
        .await?;
    log::info!(
        "read token {:?} ({}) created by {}",
        token.name,
        token.id,
        auth.actor()
    );
    reload(&rbac, &repo).await?;
    Ok(HttpResponse::Created().json(CreatedView {
        token: TokenView::new(token, body.shelf_ids.clone(), body.shelf_ids.is_empty()),
        secret,
    }))
}

/// `DELETE /api/v1/read-tokens/{id}`: 204; clients using it lose access.
/// By its creator or an instance administrator; 404 for anyone else.
pub async fn revoke(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let id = id.into_inner();
    let not_found = || ApiError::not_found("read token not found");
    let owner = repo
        .list_read_tokens()
        .await?
        .into_iter()
        .find(|t| t.id == id)
        .ok_or_else(not_found)?
        .created_by;
    // Others' tokens are not even acknowledged.
    if owner != auth.0.id && !sees_every_token(&auth, &rbac).await {
        return Err(not_found());
    }
    let token = repo.revoke_read_token(id, Utc::now()).await?;
    log::info!(
        "read token {:?} ({}) revoked by {}",
        token.name,
        token.id,
        auth.actor()
    );
    reload(&rbac, &repo).await?;
    Ok(HttpResponse::NoContent().finish())
}

pub(crate) async fn reload(rbac: &Rbac, repo: &SeaOrmRepository) -> Result<(), ApiError> {
    rbac.reload(repo)
        .await
        .map_err(|e| ApiError::Internal(format!("permission reload failed: {e}")))
}
