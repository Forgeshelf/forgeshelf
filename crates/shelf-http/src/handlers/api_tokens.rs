//! API tokens for automation: create (the token is shown once), list,
//! revoke. Creation needs a signed-in person: a token never mints another.

use std::collections::HashMap;

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::api_token::{ApiScope, ApiToken, NewApiToken};
use shelf_core::model::{GrantLevel, ObjectKind};
use shelf_core::repository::{
    ApiTokenRepository, ShelfRepository, SourceRepository, UserRepository,
};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::{AuthSettings, AuthUser};
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;

/// Longest validity offered.
const MAX_EXPIRY_DAYS: i64 = 3650;
/// Most grants in one scope.
const MAX_SCOPES: usize = 100;

/// One grant of a scope, as the API reads and writes it:
/// `{"object": "source", "id": "…", "level": "maintain"}`, without `id` for
/// the instance.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopeView {
    object: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<Uuid>,
    level: String,
}

impl From<ApiScope> for ScopeView {
    fn from(s: ApiScope) -> Self {
        Self {
            object: s.object.kind().as_str().to_owned(),
            id: (s.object != Object::Instance).then(|| s.object.id()),
            level: s.level.as_str().to_owned(),
        }
    }
}

impl ScopeView {
    fn parse(&self) -> Result<ApiScope, ApiError> {
        let kind: ObjectKind = self
            .object
            .parse()
            .map_err(|e| ApiError::bad_request(format!("scope: {e}")))?;
        let level: GrantLevel = self
            .level
            .parse()
            .map_err(|e| ApiError::bad_request(format!("scope: {e}")))?;
        let object = match (kind, self.id) {
            (ObjectKind::Instance, None) => Object::Instance,
            (ObjectKind::Instance, Some(_)) => {
                return Err(ApiError::bad_request("scope: the instance takes no id"));
            }
            (kind, Some(id)) => Object::from_parts(kind, id),
            (kind, None) => {
                return Err(ApiError::bad_request(format!(
                    "scope: a {kind} needs an id"
                )));
            }
        };
        Ok(ApiScope { object, level })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatorView {
    id: Uuid,
    username: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenView {
    id: Uuid,
    name: String,
    scopes: Vec<ScopeView>,
    created_by: CreatorView,
    created_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    last_used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    active: bool,
}

impl TokenView {
    fn new(t: ApiToken, username: String) -> Self {
        Self {
            active: t.is_active(Utc::now()),
            created_by: CreatorView {
                id: t.created_by,
                username,
            },
            id: t.id,
            name: t.name,
            scopes: t.scopes.into_iter().map(ScopeView::from).collect(),
            created_at: t.created_at,
            expires_at: t.expires_at,
            last_used_at: t.last_used_at,
            revoked_at: t.revoked_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateRequest {
    name: String,
    scopes: Vec<ScopeView>,
    /// When it expires; with neither this nor `expires_in_days`, never.
    expires_at: Option<DateTime<Utc>>,
    /// Or: in how many days, counted on the server's clock.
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

/// The object of a scope and its parents, as `AuthUser::require` takes them.
fn reach(object: Object) -> Vec<Object> {
    match object {
        Object::Instance => vec![Object::Instance],
        other => vec![other, Object::Instance],
    }
}

/// `GET /api/v1/api-tokens`: the caller's tokens; every token for an
/// instance admin.
pub async fn list(
    auth: AuthUser,
    repo: web::Data<SeaOrmRepository>,
) -> Result<web::Json<Vec<TokenView>>, ApiError> {
    auth.require_management()?;
    let everyone = auth.0.is_admin();
    let tokens = repo
        .list_api_tokens((!everyone).then_some(auth.0.id))
        .await?;
    let names: HashMap<Uuid, String> = if everyone {
        repo.list_users()
            .await?
            .into_iter()
            .map(|u| (u.id, u.username))
            .collect()
    } else {
        HashMap::from([(auth.0.id, auth.0.username.clone())])
    };
    Ok(web::Json(
        tokens
            .into_iter()
            .map(|t| {
                let name = names.get(&t.created_by).cloned().unwrap_or_default();
                TokenView::new(t, name)
            })
            .collect(),
    ))
}

/// `POST /api/v1/api-tokens`: 201 with the token, shown this once. Each
/// grant of the scope must be one the caller holds now.
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    body: web::Json<CreateRequest>,
) -> Result<HttpResponse, ApiError> {
    auth.require_session()?;
    let body = body.into_inner();
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::bad_request("name must be 1 to 100 characters"));
    }
    if body.scopes.is_empty() || body.scopes.len() > MAX_SCOPES {
        return Err(ApiError::bad_request(format!(
            "scopes must hold 1 to {MAX_SCOPES} grants"
        )));
    }
    let scopes = body
        .scopes
        .iter()
        .map(ScopeView::parse)
        .collect::<Result<Vec<_>, _>>()?;

    let now = Utc::now();
    let expires_at = match (body.expires_at, body.expires_in_days) {
        (Some(_), Some(_)) => {
            return Err(ApiError::bad_request(
                "set expiresAt or expiresInDays, not both",
            ));
        }
        (_, Some(0)) => return Err(ApiError::bad_request("expiresInDays must be at least 1")),
        // Checked first: a huge count would overflow the date.
        (_, Some(days)) if i64::from(days) > MAX_EXPIRY_DAYS => {
            return Err(ApiError::bad_request(format!(
                "expiresInDays must be at most {MAX_EXPIRY_DAYS}"
            )));
        }
        (_, Some(days)) => Some(now + Duration::days(i64::from(days))),
        (at, None) => at,
    };
    if expires_at.is_some_and(|at| at <= now) {
        return Err(ApiError::bad_request("expiresAt must be in the future"));
    }
    if expires_at.is_some_and(|at| at > now + Duration::days(MAX_EXPIRY_DAYS)) {
        return Err(ApiError::bad_request(format!(
            "expiresAt must be within {MAX_EXPIRY_DAYS} days"
        )));
    }
    // Removal at the provider does not reach Forgeshelf: tokens of such
    // accounts must expire.
    let max = settings.external_token_max_days;
    if auth.0.external.is_some()
        && expires_at.is_none_or(|at| at > now + Duration::days(i64::from(max)))
    {
        return Err(ApiError::bad_request(format!(
            "accounts from an identity provider create tokens expiring within {max} days"
        )));
    }

    // No grant beyond the caller's own; then the objects must exist.
    for scope in &scopes {
        auth.require(&rbac, &reach(scope.object), scope.level)
            .await?;
    }
    let shelves: Vec<Uuid> = repo.list_shelves().await?.iter().map(|s| s.id).collect();
    for scope in &scopes {
        match scope.object {
            Object::Instance => {}
            Object::Shelf(id) if shelves.contains(&id) => {}
            Object::Source(id) if repo.find_source(id).await?.is_some() => {}
            other => {
                return Err(ApiError::bad_request(format!("scope: unknown {other}")));
            }
        }
    }

    let secret = crate::tokens::generate_api();
    let token = repo
        .create_api_token(NewApiToken {
            name,
            created_by: auth.0.id,
            token_hash: crate::tokens::hash(&secret),
            scopes,
            expires_at,
        })
        .await?;
    log::info!(
        "API token {:?} ({}) created by {}",
        token.name,
        token.id,
        auth.actor()
    );
    Ok(HttpResponse::Created().json(CreatedView {
        token: TokenView::new(token, auth.0.username.clone()),
        secret,
    }))
}

/// `DELETE /api/v1/api-tokens/{id}`: 204, by its creator or an instance
/// admin. Calls with it fail from then on.
pub async fn revoke(
    auth: AuthUser,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    auth.require_management()?;
    let id = id.into_inner();
    let not_found = || ApiError::not_found("API token not found");
    let token = repo.find_api_token(id).await?.ok_or_else(not_found)?;
    // Others' tokens are not even acknowledged.
    if token.created_by != auth.0.id && !auth.0.is_admin() {
        return Err(not_found());
    }
    repo.revoke_api_token(id, Utc::now()).await?;
    log::info!(
        "API token {:?} ({id}) revoked by {}",
        token.name,
        auth.actor()
    );
    Ok(HttpResponse::NoContent().finish())
}
