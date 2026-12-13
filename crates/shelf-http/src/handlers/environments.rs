//! Environments of a shelf: list, create, promote, roll back, delete.

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::environment::{
    ALL_VERSIONS, Environment, EnvironmentVersion, VersionSource, rollback_target, valid_name,
};
use shelf_core::model::{Channel, GrantLevel};
use shelf_core::repository::{EnvironmentRepository, ShelfRepository};
use shelf_core::shelf::Shelf;
use shelf_persistence::SeaOrmRepository;
use shelf_sync::{PublishError, Publisher};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;

/// Versions shown per environment.
const HISTORY: usize = 10;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionView {
    id: Uuid,
    /// `snapshot` or `rollback`.
    source: &'static str,
    /// The snapshot promoted, or the version rolled back to.
    source_id: Uuid,
    /// When the promoted snapshot was published.
    snapshot_published_at: Option<DateTime<Utc>>,
    packages: usize,
    promoted_at: DateTime<Utc>,
    promoted_by: Option<Uuid>,
}

impl From<EnvironmentVersion> for VersionView {
    fn from(v: EnvironmentVersion) -> Self {
        let (source, source_id, snapshot_published_at) = match v.source {
            VersionSource::Snapshot { id, published_at } => ("snapshot", id, Some(published_at)),
            VersionSource::Rollback { version_id } => ("rollback", version_id, None),
        };
        Self {
            id: v.id,
            source,
            source_id,
            snapshot_published_at,
            packages: v.packages,
            promoted_at: v.promoted_at,
            promoted_by: v.promoted_by,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentView {
    id: Uuid,
    shelf_id: Uuid,
    name: String,
    channel: &'static str,
    created_at: DateTime<Utc>,
    /// Newest first; the first one is served.
    versions: Vec<VersionView>,
    /// Whether a promotion before the served one is left to roll back to.
    can_roll_back: bool,
}

async fn view(repo: &SeaOrmRepository, env: Environment) -> Result<EnvironmentView, ApiError> {
    let versions = repo.environment_versions(env.id, ALL_VERSIONS).await?;
    let can_roll_back = rollback_target(&versions).is_some();
    Ok(EnvironmentView {
        id: env.id,
        shelf_id: env.shelf_id,
        name: env.name,
        channel: env.channel.as_str(),
        created_at: env.created_at,
        versions: versions
            .into_iter()
            .take(HISTORY)
            .map(VersionView::from)
            .collect(),
        can_roll_back,
    })
}

async fn shelf_of(repo: &SeaOrmRepository, id: Uuid) -> Result<Shelf, ApiError> {
    repo.list_shelves()
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::not_found("shelf not found"))
}

async fn environment(repo: &SeaOrmRepository, id: Uuid) -> Result<(Shelf, Environment), ApiError> {
    let env = repo
        .find_environment(id)
        .await?
        .ok_or_else(|| ApiError::not_found("environment not found"))?;
    Ok((shelf_of(repo, env.shelf_id).await?, env))
}

fn publish_error(e: PublishError) -> ApiError {
    match e {
        PublishError::NotPublished(_) | PublishError::NothingToRollBack => {
            ApiError::Conflict(e.to_string())
        }
        PublishError::Persistence(e) => e.into(),
        other => ApiError::Internal(other.to_string()),
    }
}

/// `GET /api/v1/shelves/{id}/environments`
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<web::Json<Vec<EnvironmentView>>, ApiError> {
    let shelf = shelf_of(&repo, id.into_inner()).await?;
    auth.require(
        &rbac,
        &[Object::Shelf(shelf.id), Object::Instance],
        GrantLevel::Read,
    )
    .await?;
    let mut out = Vec::new();
    for env in repo.list_environments(shelf.id).await? {
        out.push(view(&repo, env).await?);
    }
    Ok(web::Json(out))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateRequest {
    name: String,
    channel: String,
}

/// `POST /api/v1/shelves/{id}/environments`: 201, promoted at once when
/// the channel is published.
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    publisher: web::Data<Publisher<SeaOrmRepository>>,
    id: web::Path<Uuid>,
    body: web::Json<CreateRequest>,
) -> Result<HttpResponse, ApiError> {
    let shelf = shelf_of(&repo, id.into_inner()).await?;
    auth.require(
        &rbac,
        &[Object::Shelf(shelf.id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    let body = body.into_inner();
    let name = body.name.trim().to_owned();
    if !valid_name(&name) {
        return Err(ApiError::bad_request(
            "name must be 1 to 32 lowercase letters, digits or dashes, start with a letter, \
             and not be a channel or path name",
        ));
    }
    let channel: Channel = body
        .channel
        .parse()
        .map_err(|_| ApiError::bad_request("channel must be stable or prerelease"))?;
    let env = repo.create_environment(shelf.id, &name, channel).await?;
    log::info!(
        "environment {} of shelf {} created by {}",
        env.name,
        shelf.id,
        auth.actor()
    );
    match publisher
        .promote(&shelf, &env, Some(auth.0.id), Utc::now())
        .await
    {
        Ok(_) | Err(PublishError::NotPublished(_)) => {}
        Err(e) => return Err(publish_error(e)),
    }
    Ok(HttpResponse::Created().json(view(&repo, env).await?))
}

/// `POST /api/v1/environments/{id}/promote`: pins the current snapshot of
/// the channel; 409 when the channel is not published yet.
pub async fn promote(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    publisher: web::Data<Publisher<SeaOrmRepository>>,
    id: web::Path<Uuid>,
) -> Result<web::Json<EnvironmentView>, ApiError> {
    let (shelf, env) = environment(&repo, id.into_inner()).await?;
    auth.require(
        &rbac,
        &[Object::Shelf(shelf.id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    publisher
        .promote(&shelf, &env, Some(auth.0.id), Utc::now())
        .await
        .map_err(publish_error)?;
    log::info!(
        "environment {} of shelf {} promoted by {}",
        env.name,
        shelf.id,
        auth.actor()
    );
    Ok(web::Json(view(&repo, env).await?))
}

/// `POST /api/v1/environments/{id}/rollback`: back to the previous
/// version, dated again; 409 without one.
pub async fn rollback(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    publisher: web::Data<Publisher<SeaOrmRepository>>,
    id: web::Path<Uuid>,
) -> Result<web::Json<EnvironmentView>, ApiError> {
    let (shelf, env) = environment(&repo, id.into_inner()).await?;
    auth.require(
        &rbac,
        &[Object::Shelf(shelf.id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    publisher
        .rollback(&shelf, &env, Some(auth.0.id), Utc::now())
        .await
        .map_err(publish_error)?;
    log::info!(
        "environment {} of shelf {} rolled back by {}",
        env.name,
        shelf.id,
        auth.actor()
    );
    Ok(web::Json(view(&repo, env).await?))
}

/// `DELETE /api/v1/environments/{id}`: 204; clients pointing at it get 404.
pub async fn delete(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    let (shelf, env) = environment(&repo, id.into_inner()).await?;
    auth.require(
        &rbac,
        &[Object::Shelf(shelf.id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    repo.delete_environment(env.id).await?;
    log::info!(
        "environment {} of shelf {} deleted by {}",
        env.name,
        shelf.id,
        auth.actor()
    );
    Ok(HttpResponse::NoContent().finish())
}
