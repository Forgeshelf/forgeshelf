//! Help for adding a source: repository search and a preview of the
//! package assets of the latest release.

use actix_web::web;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::model::{GrantLevel, PackageFormat};
use shelf_forge::{Forge, ForgeError, RepoRef};

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;

const SEARCH_LIMIT: usize = 8;
/// Releases looked at for the preview: the newest stable one is usually
/// among the first.
const PREVIEW_RELEASES: usize = 1;

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoView {
    owner: String,
    repo: String,
    description: Option<String>,
    stars: u64,
    private: bool,
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    owner: String,
    repo: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAsset {
    name: String,
    size: u64,
    /// `deb`, `rpm` or `apk`; null for files that are not packages.
    format: Option<&'static str>,
    /// The forge publishes its SHA-256: only such packages are served.
    verifiable: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewView {
    tag: String,
    name: Option<String>,
    prerelease: bool,
    published_at: DateTime<Utc>,
    assets: Vec<PreviewAsset>,
}

fn forge_error(e: ForgeError) -> ApiError {
    match e {
        ForgeError::NotFound => ApiError::not_found("repository not found or not accessible"),
        ForgeError::RateLimited { reset_at } => ApiError::TooManyRequests(
            "the forge quota is exhausted, try again later".into(),
            u64::try_from((reset_at - Utc::now()).num_seconds().max(1)).unwrap_or(60),
        ),
        other => ApiError::BadGateway(other.to_string()),
    }
}

async fn require_maintain(auth: &AuthUser, rbac: &Rbac) -> Result<(), ApiError> {
    // Adding a source needs this level.
    auth.require(rbac, &[Object::Instance], GrantLevel::Maintain)
        .await
}

/// `GET /api/v1/forge/repositories?q=`: repositories to pick a source from.
pub async fn search(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    forge: web::Data<dyn Forge>,
    query: web::Query<SearchQuery>,
) -> Result<web::Json<Vec<RepoView>>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let q = query.into_inner().q;
    if q.trim().chars().count() < 2 {
        return Ok(web::Json(Vec::new()));
    }
    let found = forge
        .search_repositories(&q, SEARCH_LIMIT)
        .await
        .map_err(forge_error)?;
    Ok(web::Json(
        found
            .into_iter()
            .map(|r| RepoView {
                owner: r.owner,
                repo: r.repo,
                description: r.description,
                stars: r.stars,
                private: r.private,
            })
            .collect(),
    ))
}

/// `GET /api/v1/forge/preview?owner=&repo=`: the assets of the latest
/// release and their detected format; 404 without a release.
pub async fn preview(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    forge: web::Data<dyn Forge>,
    query: web::Query<PreviewQuery>,
) -> Result<web::Json<PreviewView>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let PreviewQuery { owner, repo } = query.into_inner();
    let list = forge
        .list_releases(
            &RepoRef::new(owner.trim(), repo.trim()),
            None,
            PREVIEW_RELEASES,
        )
        .await
        .map_err(forge_error)?;
    let releases = match list.releases {
        shelf_forge::Changed::Modified { value, .. } => value,
        shelf_forge::Changed::NotModified => Vec::new(),
    };
    // The newest stable release, else the newest prerelease.
    let release = releases
        .iter()
        .find(|r| !r.prerelease)
        .or_else(|| releases.first())
        .cloned()
        .ok_or_else(|| ApiError::not_found("no published release"))?;
    let mut assets: Vec<PreviewAsset> = release
        .assets
        .into_iter()
        .map(|a| PreviewAsset {
            format: PackageFormat::from_file_name(&a.name).map(PackageFormat::as_str),
            verifiable: a.sha256.is_some(),
            name: a.name,
            size: a.size,
        })
        .collect();
    // Packages first, then by name.
    assets.sort_by(|a, b| (a.format.is_none(), &a.name).cmp(&(b.format.is_none(), &b.name)));
    Ok(web::Json(PreviewView {
        tag: release.tag,
        name: release.name,
        prerelease: release.prerelease,
        published_at: release.published_at,
        assets,
    }))
}
