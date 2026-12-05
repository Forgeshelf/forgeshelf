//! Shelves: the published repositories, their sources and contents.

use actix_web::web;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::model::{Channel, GrantLevel, Visibility};
use shelf_core::repository::{ShelfRepository, SnapshotRepository};
use shelf_core::shelf::{Shelf, ShelfContent, shelf_content, shelf_sources};
use shelf_core::snapshot::Snapshot;
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfSourceView {
    id: Uuid,
    owner: String,
    repo: String,
    enabled: bool,
}

/// What clients are served now.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedView {
    published_at: DateTime<Utc>,
    packages: usize,
}

/// Packages of a channel, what keeps it from being published, and the
/// snapshot clients currently get.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelView {
    packages: usize,
    /// Headers not indexed yet: the channel is published once they are.
    pending: usize,
    /// Selected files that are not valid packages, left out.
    invalid: usize,
    published: Option<PublishedView>,
}

impl ChannelView {
    fn new(c: &ShelfContent, snapshot: Option<Snapshot>) -> Self {
        Self {
            packages: c.packages.len(),
            pending: c.pending,
            invalid: c.invalid,
            published: snapshot.map(|s| PublishedView {
                published_at: s.published_at,
                packages: s.packages,
            }),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelsView {
    stable: ChannelView,
    prerelease: ChannelView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfView {
    id: Uuid,
    format: &'static str,
    package_format: &'static str,
    slug: String,
    name: String,
    visibility: &'static str,
    auto_include: bool,
    sources: Vec<ShelfSourceView>,
    channels: ChannelsView,
}

async fn view(repo: &SeaOrmRepository, shelf: Shelf) -> Result<ShelfView, ApiError> {
    let versions = shelf_formats::parser_versions();
    let sources = shelf_sources(&shelf, repo, repo).await?;
    let content = |channel| shelf_content(&shelf, channel, &versions, repo, repo, repo, repo);
    let stable = content(Channel::Stable).await?;
    let prerelease = content(Channel::Prerelease).await?;
    let current_stable = repo.current_snapshot(shelf.id, Channel::Stable).await?;
    let current_prerelease = repo.current_snapshot(shelf.id, Channel::Prerelease).await?;
    Ok(ShelfView {
        id: shelf.id,
        format: shelf.format.as_str(),
        package_format: shelf.format.package_format().as_str(),
        slug: shelf.slug.clone(),
        name: shelf.name.clone(),
        visibility: shelf.visibility.as_str(),
        auto_include: shelf.auto_include,
        sources: sources
            .into_iter()
            .map(|s| ShelfSourceView {
                id: s.id,
                owner: s.owner,
                repo: s.repo,
                enabled: s.enabled,
            })
            .collect(),
        channels: ChannelsView {
            stable: ChannelView::new(&stable, current_stable),
            prerelease: ChannelView::new(&prerelease, current_prerelease),
        },
    })
}

/// `GET /api/v1/shelves`: every shelf with its sources and, per channel,
/// how many packages it publishes and how many it waits for.
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
) -> Result<web::Json<Vec<ShelfView>>, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Read)
        .await?;
    let mut views = Vec::new();
    for shelf in repo.list_shelves().await? {
        views.push(view(&repo, shelf).await?);
    }
    Ok(web::Json(views))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VisibilityRequest {
    visibility: String,
}

/// `PUT /api/v1/shelves/{id}/visibility`: `public` (anonymous clients) or
/// `private` (read tokens only). Needs `admin` on the shelf or instance.
pub async fn set_visibility(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
    body: web::Json<VisibilityRequest>,
) -> Result<web::Json<ShelfView>, ApiError> {
    let id = id.into_inner();
    auth.require(
        &rbac,
        &[Object::Shelf(id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    let visibility: Visibility = body
        .visibility
        .parse()
        .map_err(|_| ApiError::bad_request("visibility must be public or private"))?;
    let shelf = repo.set_shelf_visibility(id, visibility).await?;
    crate::handlers::tokens::reload(&rbac, &repo).await?;
    Ok(web::Json(view(&repo, shelf).await?))
}
