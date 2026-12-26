//! Help for adding a source: repository search and a preview of the
//! package assets of the latest release.

use actix_web::web;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::model::{GrantLevel, PackageFormat};
use shelf_core::repository::{ForgeRepository, SourceRepository};
use shelf_forge::{ForgeEntry, ForgeError, ForgeSet, RepoRef};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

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
    /// Forge name; GitHub by default.
    forge: Option<String>,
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
    /// Forge name; GitHub by default.
    forge: Option<String>,
}

/// A configured forge, for picking where a source lives.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeView {
    id: Uuid,
    name: String,
    /// `github`, `forgejo` (Forgejo and Gitea) or `gitlab`.
    kind: &'static str,
    /// Where repositories are browsed: `https://github.com/{owner}/{repo}`.
    web_url: String,
}

/// `GET /api/v1/forges`: the configured forges, GitHub first. Without read
/// on the instance, only the forges of the sources the caller reads.
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    forges: web::Data<ForgeSet>,
) -> Result<web::Json<Vec<ForgeView>>, ApiError> {
    let shown: Option<Vec<Uuid>> = if auth.can(&rbac, &[Object::Instance], GrantLevel::Read).await {
        None
    } else {
        let sources =
            crate::handlers::sources::readable(&auth, &rbac, repo.list_sources().await?).await;
        Some(sources.iter().map(|s| s.forge_id).collect())
    };
    let known = repo.list_forges().await?;
    Ok(web::Json(
        forges
            .entries()
            .iter()
            .filter(|e| shown.as_ref().is_none_or(|ids| ids.contains(&e.id)))
            .filter_map(|e| known.iter().find(|f| f.id == e.id))
            .map(|f| ForgeView {
                id: f.id,
                name: f.name.clone(),
                kind: f.kind.as_str(),
                web_url: f.web_url(),
            })
            .collect(),
    ))
}

/// The forge named `name`, GitHub without one.
pub fn pick<'a>(forges: &'a ForgeSet, name: Option<&str>) -> Result<&'a ForgeEntry, ApiError> {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        None => Ok(&forges.entries()[0]),
        Some(name) => forges
            .by_name(name)
            .ok_or_else(|| ApiError::bad_request(format!("unknown forge {name:?}"))),
    }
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
    /// Whether the forge reports the repository private; null when it
    /// cannot tell.
    private: Option<bool>,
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
    forges: web::Data<ForgeSet>,
    query: web::Query<SearchQuery>,
) -> Result<web::Json<Vec<RepoView>>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let SearchQuery { q, forge } = query.into_inner();
    let forge = pick(&forges, forge.as_deref())?;
    if q.trim().chars().count() < 2 {
        return Ok(web::Json(Vec::new()));
    }
    let found = forge
        .client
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
/// release and their detected format, and whether the repository is
/// private; 404 without a release.
pub async fn preview(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    forges: web::Data<ForgeSet>,
    query: web::Query<PreviewQuery>,
) -> Result<web::Json<PreviewView>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let PreviewQuery { owner, repo, forge } = query.into_inner();
    let forge = pick(&forges, forge.as_deref())?;
    // They become part of an API path sent with the forge's token.
    let (owner, repo) = (owner.trim(), repo.trim());
    if !shelf_core::source::valid_repository(owner, repo) {
        return Err(ApiError::bad_request(
            "owner and repo must be repository names",
        ));
    }
    let list = forge
        .client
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
    let private = forge
        .client
        .is_private(&RepoRef::new(owner, repo))
        .await
        .unwrap_or(None);
    Ok(web::Json(PreviewView {
        tag: release.tag,
        name: release.name,
        prerelease: release.prerelease,
        published_at: release.published_at,
        assets,
        private,
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn web_addresses_come_from_api_roots() {
        assert_eq!(
            shelf_core::repository::web_url("https://api.github.com"),
            "https://github.com"
        );
        assert_eq!(
            shelf_core::repository::web_url("https://ghe.example/api/v3/"),
            "https://ghe.example"
        );
        assert_eq!(
            shelf_core::repository::web_url("https://codeberg.org"),
            "https://codeberg.org"
        );
    }
}
