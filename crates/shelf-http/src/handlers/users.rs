//! User accounts and their permission grants: instance administrators only.

use std::collections::BTreeMap;

use actix_web::{HttpRequest, HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::{Grant, Object, Subject};
use shelf_core::model::{GrantLevel, ObjectKind, Role};
use shelf_core::repository::{AccessRepository, ShelfRepository, SourceRepository, UserRepository};
use shelf_core::user::{ExternalIdentity, NewUser, User, UserUpdate};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::{AuthSettings, AuthUser, hash_password};
use crate::handlers::error::ApiError;
use crate::handlers::tokens::reload;
use crate::rbac::Rbac;

const MIN_PASSWORD_LEN: usize = 8;
const MAX_PASSWORD_LEN: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantView {
    /// `instance`, `shelf` or `source`.
    object: String,
    /// The shelf or source; absent for `instance`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<Uuid>,
    /// `read`, `maintain` or `admin`.
    level: String,
    /// `local` (given by hand) or the provider whose rules gave it. Grants
    /// sent back with another origin than `local` are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserAdminView {
    id: Uuid,
    username: String,
    display_name: String,
    role: &'static str,
    disabled_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    grants: Vec<GrantView>,
    /// Identity provider of an external account; null for local ones.
    provider: Option<String>,
    /// False for external accounts: they cannot sign in with a password.
    has_password: bool,
    /// The role was set by hand: provider rules leave it alone.
    role_pinned: bool,
    /// The provider's subject for an external account.
    external_subject: Option<String>,
}

fn view(user: User, grants: &[(Grant, String)]) -> UserAdminView {
    let subject = Subject::User(user.id);
    UserAdminView {
        grants: grants
            .iter()
            .filter(|(g, _)| g.subject == subject)
            .map(|(g, origin)| GrantView {
                object: g.object.kind().as_str().to_owned(),
                id: (g.object != Object::Instance).then(|| g.object.id()),
                level: g.level.as_str().to_owned(),
                origin: Some(origin.clone()),
            })
            .collect(),
        provider: user.external.as_ref().map(|e| e.provider.clone()),
        has_password: user.has_password(),
        role_pinned: user.role_pinned,
        external_subject: user.external.as_ref().map(|e| e.subject.clone()),
        id: user.id,
        username: user.username,
        display_name: user.display_name,
        role: user.role.as_str(),
        disabled_at: user.disabled_at,
        created_at: user.created_at,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateRequest {
    username: String,
    display_name: Option<String>,
    password: String,
    role: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateRequest {
    display_name: String,
    role: String,
    disabled: bool,
    /// A new password; absent keeps the current one.
    password: Option<String>,
    /// Pins the role against provider rules; absent keeps the current state.
    #[serde(default)]
    role_pinned: Option<bool>,
}

async fn require_admin(auth: &AuthUser, rbac: &Rbac) -> Result<(), ApiError> {
    auth.require(rbac, &[Object::Instance], GrantLevel::Admin)
        .await
}

/// Only accounts with the `admin` role give or take it, or manage the
/// accounts that have it: an `admin` grant on the instance could otherwise
/// raise its holder to a role no grant can take back.
pub(crate) fn require_admin_role(auth: &AuthUser) -> Result<(), ApiError> {
    if auth.0.is_admin() {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

fn parse_role(role: &str) -> Result<Role, ApiError> {
    role.parse()
        .map_err(|_| ApiError::bad_request("role must be admin or user"))
}

fn check_username(username: &str) -> Result<(), ApiError> {
    let valid = (1..=64).contains(&username.chars().count())
        && username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if valid {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "username must be 1 to 64 letters, digits, dots, dashes or underscores",
        ))
    }
}

fn check_display_name(name: &str) -> Result<(), ApiError> {
    if (1..=100).contains(&name.chars().count()) {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "display name must be 1 to 100 characters",
        ))
    }
}

async fn hash(password: String) -> Result<String, ApiError> {
    let len = password.chars().count();
    if !(MIN_PASSWORD_LEN..=MAX_PASSWORD_LEN).contains(&len) {
        return Err(ApiError::bad_request(format!(
            "password must be {MIN_PASSWORD_LEN} to {MAX_PASSWORD_LEN} characters"
        )));
    }
    web::block(move || hash_password(&password))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
}

/// `GET /api/v1/users`
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
) -> Result<web::Json<Vec<UserAdminView>>, ApiError> {
    require_admin(&auth, &rbac).await?;
    let grants = repo.list_grants_with_origin().await?;
    Ok(web::Json(
        repo.list_users()
            .await?
            .into_iter()
            .map(|u| view(u, &grants))
            .collect(),
    ))
}

/// `POST /api/v1/users`: 201; 409 when the user name is taken.
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    body: web::Json<CreateRequest>,
) -> Result<HttpResponse, ApiError> {
    require_admin(&auth, &rbac).await?;
    // The new account has a password: a token must not open sessions.
    auth.require_session()?;
    let body = body.into_inner();
    let username = body.username.trim().to_owned();
    check_username(&username)?;
    let display_name = body
        .display_name
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| username.clone());
    check_display_name(&display_name)?;
    let role = parse_role(&body.role)?;
    if role == Role::Admin {
        require_admin_role(&auth)?;
    }
    if repo.find_user_by_username(&username).await?.is_some() {
        return Err(ApiError::Conflict(format!(
            "user {username:?} already exists"
        )));
    }
    let user = repo
        .create_user(NewUser {
            username,
            display_name,
            password_hash: hash(body.password).await?,
            role,
        })
        .await?;
    log::info!("user {} created by {}", user.username, auth.actor());
    Ok(HttpResponse::Created().json(view(user, &[])))
}

/// `PUT /api/v1/users/{id}`: display name, role, disabled, password.
/// Giving the `admin` role, or editing an account that has it, takes that
/// role. Administrators cannot demote or disable themselves, and an instance
/// keeps at least one active administrator (checked in the transaction
/// that writes the change).
/// A new password ends the account's sessions; an administrator changing
/// their own gets a new session in the response.
pub async fn update(
    req: HttpRequest,
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    id: web::Path<Uuid>,
    body: web::Json<UpdateRequest>,
) -> Result<HttpResponse, ApiError> {
    require_admin(&auth, &rbac).await?;
    let id = id.into_inner();
    let body = body.into_inner();
    let display_name = body.display_name.trim().to_owned();
    check_display_name(&display_name)?;
    let role = parse_role(&body.role)?;
    let stays_admin = role == Role::Admin && !body.disabled;
    if id == auth.0.id && !stays_admin {
        return Err(ApiError::bad_request(
            "you cannot remove your own administrator role or disable yourself",
        ));
    }
    let target = repo
        .find_user(id)
        .await?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    // Unpinned, provider rules could give the admin role.
    let pin_changes = body.role_pinned.is_some_and(|p| p != target.role_pinned);
    if target.is_admin() || role == Role::Admin || pin_changes {
        require_admin_role(&auth)?;
    }
    let password_hash = match body.password {
        // Setting a password opens a session: not for a token.
        Some(p) => {
            auth.require_session()?;
            // The provider's rules may raise the account to the admin role,
            // and whoever set the password signs in to it.
            if target.external.is_some() {
                require_admin_role(&auth)?;
            }
            Some(hash(p).await?)
        }
        None => None,
    };
    let user = repo
        .update_user(
            id,
            UserUpdate {
                display_name,
                role,
                disabled: body.disabled,
                password_hash,
                role_pinned: body.role_pinned,
                local_password_only: !auth.0.is_admin(),
            },
            Utc::now(),
        )
        .await?;
    log::info!("user {} updated by {}", user.username, auth.actor());
    // A disabled or demoted user's read tokens lose access: permissions change.
    reload(&rbac, &repo).await?;
    let grants = repo.list_grants_with_origin().await?;
    respond(&req, &settings, &auth, user, &grants)
}

/// The account's view; with a new session cookie when the change ended the
/// caller's own sessions.
fn respond(
    req: &HttpRequest,
    settings: &AuthSettings,
    auth: &AuthUser,
    user: User,
    grants: &[(Grant, String)],
) -> Result<HttpResponse, ApiError> {
    let mut response = HttpResponse::Ok();
    if user.id == auth.0.id && user.session_epoch != auth.0.session_epoch {
        let (token, _) = settings.issue_for(&user)?;
        response.cookie(crate::handlers::auth::session_cookie(
            req,
            token,
            settings.ttl_for(&user),
        ));
    }
    Ok(response.json(view(user, grants)))
}

/// `PUT /api/v1/users/{id}/grants`: replaces the grants given by hand;
/// those from a provider's rules stay.
/// Several grants on one object keep the highest level.
pub async fn set_grants(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
    body: web::Json<Vec<GrantView>>,
) -> Result<web::Json<UserAdminView>, ApiError> {
    require_admin(&auth, &rbac).await?;
    let id = id.into_inner();
    let user = repo
        .find_user(id)
        .await?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    let shelves: Vec<Uuid> = repo.list_shelves().await?.iter().map(|s| s.id).collect();
    let mut wanted: BTreeMap<(&'static str, Uuid), (Object, GrantLevel)> = BTreeMap::new();
    for g in body
        .into_inner()
        .into_iter()
        .filter(|g| g.origin.as_deref().is_none_or(|o| o == "local"))
    {
        let kind: ObjectKind = g
            .object
            .parse()
            .map_err(|_| ApiError::bad_request("object must be instance, shelf or source"))?;
        let level: GrantLevel = g
            .level
            .parse()
            .map_err(|_| ApiError::bad_request("level must be read, maintain or admin"))?;
        let object = match (kind, g.id) {
            (ObjectKind::Instance, None) => Object::Instance,
            (ObjectKind::Shelf, Some(shelf)) if shelves.contains(&shelf) => Object::Shelf(shelf),
            (ObjectKind::Source, Some(source)) if repo.find_source(source).await?.is_some() => {
                Object::Source(source)
            }
            (ObjectKind::Instance, Some(_)) => {
                return Err(ApiError::bad_request("an instance grant takes no id"));
            }
            (_, None) => return Err(ApiError::bad_request("a shelf or source grant needs an id")),
            (_, Some(other)) => {
                return Err(ApiError::bad_request(format!(
                    "unknown shelf or source {other}"
                )));
            }
        };
        let key = (object.kind().as_str(), object.id());
        let level = match wanted.get(&key) {
            Some((_, current)) if current.implied().len() >= level.implied().len() => *current,
            _ => level,
        };
        wanted.insert(key, (object, level));
    }
    let grants = wanted.into_values().collect();
    repo.replace_user_grants(id, grants, auth.0.id).await?;
    log::info!("grants of user {id} replaced by {}", auth.actor());
    reload(&rbac, &repo).await?;
    let grants = repo.list_grants_with_origin().await?;
    Ok(web::Json(view(user, &grants)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdentityRequest {
    /// `oidc`, `github` or `ldap`.
    provider: String,
    /// The provider's stable subject: `sub`, or the numeric GitHub id.
    subject: String,
}

/// `PUT /api/v1/users/{id}/identity`: links the account to an external
/// identity, which then signs in to it; 409 when another account has it.
/// Linking and unlinking take the admin role, and end the account's
/// sessions. Linking someone else's account removes its local password.
pub async fn link_identity(
    req: HttpRequest,
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    id: web::Path<Uuid>,
    body: web::Json<IdentityRequest>,
) -> Result<HttpResponse, ApiError> {
    require_admin(&auth, &rbac).await?;
    // The identity then signs in to the account: not for a token.
    auth.require_session()?;
    let IdentityRequest { provider, subject } = body.into_inner();
    if !crate::handlers::group_rules::PROVIDERS.contains(&provider.as_str()) {
        return Err(ApiError::bad_request(
            "provider must be oidc, github or ldap",
        ));
    }
    let subject = subject.trim().to_owned();
    if !(1..=255).contains(&subject.chars().count()) {
        return Err(ApiError::bad_request("subject must be 1 to 255 characters"));
    }
    // The identity's group rules may give the admin role, now or later.
    require_admin_role(&auth)?;
    let id = id.into_inner();
    let user = repo
        .link_external_identity(
            id,
            Some(ExternalIdentity { provider, subject }),
            id != auth.0.id,
        )
        .await?;
    log::info!(
        "identity of user {} linked by {}",
        user.username,
        auth.actor()
    );
    let grants = repo.list_grants_with_origin().await?;
    respond(&req, &settings, &auth, user, &grants)
}

/// `DELETE /api/v1/users/{id}/identity`: unlinks; refused for an account
/// without password, which nobody could sign in to any more.
pub async fn unlink_identity(
    req: HttpRequest,
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    require_admin(&auth, &rbac).await?;
    require_admin_role(&auth)?;
    let id = id.into_inner();
    let user = repo
        .find_user(id)
        .await?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    if !user.has_password() {
        return Err(ApiError::bad_request(
            "set a password first: without one, nobody could sign in to this account",
        ));
    }
    let user = repo.link_external_identity(id, None, false).await?;
    log::info!(
        "identity of user {} unlinked by {}",
        user.username,
        auth.actor()
    );
    let grants = repo.list_grants_with_origin().await?;
    respond(&req, &settings, &auth, user, &grants)
}

/// `POST /api/v1/users/{id}/unlock`: forgets the failed sign-ins on the
/// account, for an owner kept out by someone else's attempts (204).
pub async fn unlock(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    throttle: web::Data<crate::throttle::LoginThrottle>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    require_admin(&auth, &rbac).await?;
    let user = repo
        .find_user(id.into_inner())
        .await?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    let directory = user
        .external
        .as_ref()
        .filter(|e| e.provider == crate::ldap::PROVIDER)
        .map(|e| e.subject.as_str());
    throttle.unlock(&user.username, directory);
    log::info!(
        "failed sign-ins of user {} cleared by {}",
        user.username,
        auth.actor()
    );
    Ok(HttpResponse::NoContent().finish())
}
