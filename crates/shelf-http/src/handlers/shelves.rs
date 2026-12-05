//! Shelves: the published repositories, their sources and contents.

use actix_web::web;
use serde::Serialize;
use shelf_core::access::Object;
use shelf_core::model::{Channel, GrantLevel};
use shelf_core::repository::ShelfRepository;
use shelf_core::shelf::{Shelf, ShelfContent, shelf_content, shelf_sources};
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

/// Packages of a channel, and what keeps it from being published.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelView {
    packages: usize,
    /// Headers not indexed yet: the channel is published once they are.
    pending: usize,
    /// Selected files that are not valid packages, left out.
    invalid: usize,
}

impl From<&ShelfContent> for ChannelView {
    fn from(c: &ShelfContent) -> Self {
        Self {
            packages: c.packages.len(),
            pending: c.pending,
            invalid: c.invalid,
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
            stable: (&stable).into(),
            prerelease: (&prerelease).into(),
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
