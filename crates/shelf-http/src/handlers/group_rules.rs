//! Rules from an identity provider's groups to a role or grants:
//! instance administrators only. A new rule applies at the next sign-in;
//! a deleted one is taken back at once.

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::group_rule::{GroupRule, RuleGives};
use shelf_core::model::{GrantLevel, ObjectKind};
use shelf_core::repository::{ShelfRepository, SourceRepository};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::handlers::tokens::reload;
use crate::rbac::Rbac;

/// Providers rules may name.
pub const PROVIDERS: &[&str] = &["oidc", "github", "ldap"];

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuleInput {
    provider: String,
    group: String,
    /// `admin`, or absent for a grant.
    #[serde(default)]
    role: Option<String>,
    /// `instance`, `shelf` or `source`, with a grant.
    #[serde(default)]
    object: Option<String>,
    /// The shelf or source.
    #[serde(default)]
    id: Option<Uuid>,
    /// `read`, `maintain` or `admin`, with a grant.
    #[serde(default)]
    level: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleView {
    id: Uuid,
    provider: String,
    group: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    object: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    object_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<&'static str>,
    /// An LDAP rule naming a group by its short name: it matches that name
    /// in any branch of the directory. New rules name the full DN.
    deprecated: bool,
    created_at: DateTime<Utc>,
}

/// An LDAP rule naming its group by short name.
pub fn is_deprecated(rule: &GroupRule) -> bool {
    rule.provider == crate::ldap::PROVIDER && !crate::ldap::is_dn(&rule.group)
}

fn view(rule: GroupRule) -> RuleView {
    let deprecated = is_deprecated(&rule);
    let (role, object, object_id, level) = match rule.gives {
        RuleGives::Admin => (Some("admin"), None, None, None),
        RuleGives::Grant(object, level) => (
            None,
            Some(object.kind().as_str()),
            (object != Object::Instance).then(|| object.id()),
            Some(level.as_str()),
        ),
    };
    RuleView {
        id: rule.id,
        provider: rule.provider,
        group: rule.group,
        role,
        object,
        object_id,
        level,
        deprecated,
        created_at: rule.created_at,
    }
}

async fn require_admin(auth: &AuthUser, rbac: &Rbac) -> Result<(), ApiError> {
    auth.require(rbac, &[Object::Instance], GrantLevel::Admin)
        .await
}

/// `GET /api/v1/group-rules`
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
) -> Result<web::Json<Vec<RuleView>>, ApiError> {
    require_admin(&auth, &rbac).await?;
    Ok(web::Json(
        repo.list_group_rules()
            .await?
            .into_iter()
            .map(view)
            .collect(),
    ))
}

/// `POST /api/v1/group-rules`: 201; 409 when a rule already gives the same
/// to the same group (LDAP DNs compared normalized).
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    body: web::Json<RuleInput>,
) -> Result<HttpResponse, ApiError> {
    require_admin(&auth, &rbac).await?;
    let body = body.into_inner();
    if !PROVIDERS.contains(&body.provider.as_str()) {
        return Err(ApiError::bad_request(
            "provider must be oidc, github or ldap",
        ));
    }
    let group = if body.provider == crate::ldap::PROVIDER {
        shelf_core::group_rule::trim_unescaped(&body.group)
    } else {
        body.group.trim()
    };
    if !(1..=200).contains(&group.chars().count()) {
        return Err(ApiError::bad_request("group must be 1 to 200 characters"));
    }
    if body.provider == crate::ldap::PROVIDER && !crate::ldap::is_dn(group) {
        return Err(ApiError::bad_request(
            "an LDAP rule names the group's full DN (cn=…,ou=…,dc=…)",
        ));
    }
    let gives = match (
        body.role.as_deref(),
        body.object.as_deref(),
        body.level.as_deref(),
    ) {
        (Some("admin"), None, None) => RuleGives::Admin,
        (None, Some(object), Some(level)) => {
            let kind: ObjectKind = object
                .parse()
                .map_err(|_| ApiError::bad_request("object must be instance, shelf or source"))?;
            let level: GrantLevel = level
                .parse()
                .map_err(|_| ApiError::bad_request("level must be read, maintain or admin"))?;
            let object = match (kind, body.id) {
                (ObjectKind::Instance, None) => Object::Instance,
                (ObjectKind::Shelf, Some(id))
                    if repo.list_shelves().await?.iter().any(|s| s.id == id) =>
                {
                    Object::Shelf(id)
                }
                (ObjectKind::Source, Some(id)) if repo.find_source(id).await?.is_some() => {
                    Object::Source(id)
                }
                (ObjectKind::Instance, Some(_)) => {
                    return Err(ApiError::bad_request("an instance grant takes no id"));
                }
                (_, None) => {
                    return Err(ApiError::bad_request("a shelf or source grant needs an id"));
                }
                (_, Some(id)) => {
                    return Err(ApiError::bad_request(format!(
                        "unknown shelf or source {id}"
                    )));
                }
            };
            RuleGives::Grant(object, level)
        }
        _ => {
            return Err(ApiError::bad_request(
                "a rule gives either the admin role or a grant (object and level)",
            ));
        }
    };
    if gives == RuleGives::Admin {
        crate::handlers::users::require_admin_role(&auth)?;
    }
    let key = shelf_core::group_rule::group_key(&body.provider, group);
    if repo.list_group_rules().await?.iter().any(|r| {
        r.provider == body.provider
            && r.gives == gives
            && shelf_core::group_rule::group_key(&r.provider, &r.group) == key
    }) {
        return Err(ApiError::Conflict(
            "a rule already gives this to this group".into(),
        ));
    }
    let rule = repo.create_group_rule(&body.provider, group, gives).await?;
    log::info!(
        "group rule {} ({} {}) created by {}",
        rule.id,
        rule.provider,
        rule.group,
        auth.actor()
    );
    Ok(HttpResponse::Created().json(view(rule)))
}

/// `DELETE /api/v1/group-rules/{id}`: 204. What the rule gave is taken
/// back at once (`delete_group_rule`).
pub async fn delete(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    require_admin(&auth, &rbac).await?;
    let id = id.into_inner();
    let rule = repo
        .list_group_rules()
        .await?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| ApiError::not_found("rule not found"))?;
    if rule.gives == RuleGives::Admin {
        crate::handlers::users::require_admin_role(&auth)?;
    }
    let removal = repo
        .delete_group_rule(id)
        .await?
        .ok_or_else(|| ApiError::not_found("rule not found"))?;
    log::info!(
        "group rule {id} deleted by {}: {} grants taken back, demoted: {:?}",
        auth.actor(),
        removal.grants,
        removal.demoted
    );
    if let Some(kept) = &removal.kept {
        log::warn!("group rule {id}: {kept} stays administrator, the last one");
    }
    reload(&rbac, &repo).await?;
    Ok(HttpResponse::NoContent().finish())
}
