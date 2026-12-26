//! `/api/v1/sources`: watched repositories and their selection rules.
//!
//! Read: `read` on the instance (or on the source). Write: `maintain`.
//! Instance admins pass every check.

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::model::{GrantLevel, PackageFormat};
use shelf_core::package::{IndexState, MetaKey};
use shelf_core::release::Asset;
use shelf_core::repository::{
    PackageMetaRepository, RecipeRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::source::{DEFAULT_POLL_INTERVAL_SECS, SelectionRules, Source, SourceInput};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;
use crate::worker::PollTrigger;

fn default_true() -> bool {
    true
}

fn default_poll_interval() -> u32 {
    DEFAULT_POLL_INTERVAL_SECS
}

/// Body of `POST /sources` and `PUT /sources/{id}`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceRequest {
    /// Forge name, at creation only; GitHub by default.
    #[serde(default)]
    forge: Option<String>,
    owner: String,
    repo: String,
    #[serde(default = "default_true")]
    enabled: bool,
    /// Kept out of the shelves gathering every source and of `/gh/`.
    /// Omitted: unless the forge reports the repository public, at
    /// creation and when the repository changes; unchanged otherwise.
    #[serde(default)]
    private: Option<bool>,
    formats: Vec<String>,
    #[serde(default)]
    architectures: Vec<String>,
    include_pattern: Option<String>,
    exclude_pattern: Option<String>,
    keep_releases: Option<u32>,
    #[serde(default)]
    include_prereleases: bool,
    #[serde(default = "default_poll_interval")]
    poll_interval_secs: u32,
}

impl SourceRequest {
    fn into_input(self) -> Result<SourceInput, ApiError> {
        let formats = self
            .formats
            .iter()
            .map(|f| {
                f.parse::<PackageFormat>()
                    .map_err(|_| ApiError::bad_request(format!("unknown package format {f:?}")))
            })
            .collect::<Result<_, _>>()?;
        SourceInput {
            owner: self.owner,
            repo: self.repo,
            enabled: self.enabled,
            private: false,
            rules: SelectionRules {
                formats,
                architectures: self.architectures,
                include_pattern: self.include_pattern,
                exclude_pattern: self.exclude_pattern,
                keep_releases: self.keep_releases,
                include_prereleases: self.include_prereleases,
            },
            poll_interval_secs: self.poll_interval_secs,
        }
        .validated()
        .map_err(|e| ApiError::bad_request(e.0))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    id: Uuid,
    forge_id: Uuid,
    owner: String,
    repo: String,
    enabled: bool,
    private: bool,
    formats: Vec<&'static str>,
    architectures: Vec<String>,
    include_pattern: Option<String>,
    exclude_pattern: Option<String>,
    keep_releases: Option<u32>,
    include_prereleases: bool,
    poll_interval_secs: u32,
    last_polled_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<Source> for SourceView {
    fn from(s: Source) -> Self {
        Self {
            id: s.id,
            forge_id: s.forge_id,
            owner: s.owner,
            repo: s.repo,
            enabled: s.enabled,
            private: s.private,
            formats: s.rules.formats.iter().map(|f| f.as_str()).collect(),
            architectures: s.rules.architectures,
            include_pattern: s.rules.include_pattern,
            exclude_pattern: s.rules.exclude_pattern,
            keep_releases: s.rules.keep_releases,
            include_prereleases: s.rules.include_prereleases,
            poll_interval_secs: s.poll_interval_secs,
            last_polled_at: s.last_polled_at,
            last_error: s.last_error,
            created_at: s.created_at,
            updated_at: s.updated_at,
        }
    }
}

fn scope(id: Uuid) -> [Object; 2] {
    [Object::Source(id), Object::Instance]
}

fn not_found() -> ApiError {
    ApiError::not_found("source not found")
}

/// Whether the forge reports `owner/repo` private; private when it cannot
/// tell or be asked, so that a failure never publishes a private
/// repository.
async fn forge_says_private(forge: &dyn shelf_forge::Forge, owner: &str, repo: &str) -> bool {
    match forge
        .is_private(&shelf_forge::RepoRef::new(owner, repo))
        .await
    {
        Ok(Some(private)) => private,
        Ok(None) => true,
        Err(e) => {
            log::warn!("visibility of {owner}/{repo}: {e}; the source is private");
            true
        }
    }
}

/// The sources of `sources` the caller reads, through the instance or the
/// source itself.
pub(crate) async fn readable(auth: &AuthUser, rbac: &Rbac, sources: Vec<Source>) -> Vec<Source> {
    let mut out = Vec::with_capacity(sources.len());
    for source in sources {
        if auth.can(rbac, &scope(source.id), GrantLevel::Read).await {
            out.push(source);
        }
    }
    out
}

/// `GET /api/v1/sources`: the sources the caller reads, none without any
/// grant.
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
) -> Result<web::Json<Vec<SourceView>>, ApiError> {
    let sources = readable(&auth, &rbac, repo.list_sources().await?).await;
    Ok(web::Json(
        sources.into_iter().map(SourceView::from).collect(),
    ))
}

/// `POST /api/v1/sources`: 201, or 409 if the repository is already watched.
/// The first poll is queued right away.
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    trigger: Option<web::Data<PollTrigger>>,
    forges: web::Data<shelf_forge::ForgeSet>,
    body: web::Json<SourceRequest>,
) -> Result<HttpResponse, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Maintain)
        .await?;
    let body = body.into_inner();
    let forge = crate::handlers::forge::pick(&forges, body.forge.as_deref())?;
    let private = body.private;
    let mut input = body.into_input()?;
    input.private = match private {
        Some(private) => private,
        None => forge_says_private(forge.client.as_ref(), &input.owner, &input.repo).await,
    };
    let source = repo.create_source(forge.id, input).await?;
    log::info!(
        "source {}/{} created by {}",
        source.owner,
        source.repo,
        auth.actor()
    );
    if let Some(trigger) = trigger
        && source.enabled
    {
        trigger.request(source.id);
    }
    Ok(HttpResponse::Created().json(SourceView::from(source)))
}

/// `GET /api/v1/sources/{id}`
pub async fn get(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<web::Json<SourceView>, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Read).await?;
    let source = repo.find_source(id).await?.ok_or_else(not_found)?;
    Ok(web::Json(source.into()))
}

/// `PUT /api/v1/sources/{id}`: replace every editable field. Pointing the
/// source at another repository, or changing whether it is private, takes
/// what creating one takes, and the right to write its recipe when it has
/// one for the former.
#[allow(clippy::too_many_arguments)]
pub async fn update(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    recipes: Option<web::Data<crate::handlers::recipes::RecipeAccess>>,
    forges: web::Data<shelf_forge::ForgeSet>,
    publisher: web::Data<shelf_sync::Publisher<SeaOrmRepository>>,
    id: web::Path<Uuid>,
    body: web::Json<SourceRequest>,
) -> Result<web::Json<SourceView>, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Maintain)
        .await?;
    let body = body.into_inner();
    let private = body.private;
    let mut input = body.into_input()?;
    let existing = repo.find_source(id).await?.ok_or_else(not_found)?;
    let moved = (existing.owner.as_str(), existing.repo.as_str())
        != (input.owner.as_str(), input.repo.as_str());
    if moved {
        auth.require(&rbac, &[Object::Instance], GrantLevel::Maintain)
            .await?;
        if repo.find_recipe(id).await?.is_some() {
            crate::handlers::recipes::require_writer(&auth, &rbac, recipes, id).await?;
        }
    }
    input.private = match private {
        Some(private) => private,
        None if existing.private => true,
        None if moved => match forges.get(existing.forge_id) {
            Some(forge) => {
                forge_says_private(forge.client.as_ref(), &input.owner, &input.repo).await
            }
            None => true,
        },
        None => existing.private,
    };
    if input.private != existing.private {
        auth.require(&rbac, &[Object::Instance], GrantLevel::Maintain)
            .await?;
    }
    if moved {
        log::info!(
            "source {id} moved from {}/{} to {}/{} by {}",
            existing.owner,
            existing.repo,
            input.owner,
            input.repo,
            auth.actor()
        );
    }
    let private = input.private;
    let gone = |e| match e {
        shelf_core::repository::PersistenceError::NotFound => not_found(),
        other => other.into(),
    };
    // Updated and switched together, or not at all: a source switched
    // since `existing` was read is a conflict, never switched back.
    let privacy = shelf_persistence::PrivacySwitch {
        expected: existing.private,
        private,
    };
    let (source, switched) = repo
        .update_source_with_privacy(id, input, Some(privacy))
        .await
        .map_err(gone)?;
    if let Some(private) = switched {
        log::info!(
            "source {id} made {} by {}",
            if private { "private" } else { "public" },
            auth.actor()
        );
        if private {
            // Out of the shared shelves and its /gh/ ones now, not at the next round.
            crate::visibility::publish_for_private_sources(
                &repo,
                &publisher,
                "after a source was made private",
                true,
            )
            .await;
            if let Err(e) = crate::visibility::warn_public_shelves_listing(&repo, &source).await {
                log::warn!("looking for public shelves listing source {id}: {e}");
            }
        }
    }
    log::info!("source {id} updated by {}", auth.actor());
    Ok(web::Json(source.into()))
}

/// `DELETE /api/v1/sources/{id}`: 204. Its releases, assets and built
/// packages go with it.
pub async fn delete(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    cache: web::Data<crate::cache::PackageCache>,
    builder: Option<web::Data<shelf_sync::Builder>>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Maintain)
        .await?;
    // Built packages go with the source: their files are not in the
    // cache, so nothing else would ever delete them.
    let built: Vec<String> = repo
        .list_built_assets()
        .await?
        .into_iter()
        .filter(|b| b.source_id == id)
        .filter_map(|b| b.asset.built_storage_key().map(str::to_owned))
        .collect();
    repo.delete_source(id).await.map_err(|e| match e {
        shelf_core::repository::PersistenceError::NotFound => not_found(),
        other => other.into(),
    })?;
    if let Some(builder) = builder {
        // Under the builder's lock: a build storing the same bytes for
        // another source keeps its file.
        match builder.delete_built_files(&built).await {
            Ok(failed) => {
                for (key, e) in failed {
                    log::warn!("deleting built package {key} of source {id}: {e}");
                }
            }
            Err(e) => log::warn!("built packages of source {id} left behind: {e}"),
        }
    } else {
        let still_used: std::collections::HashSet<String> = repo
            .list_built_assets()
            .await?
            .into_iter()
            .filter_map(|b| b.asset.built_storage_key().map(str::to_owned))
            .collect();
        for key in built.iter().filter(|k| !still_used.contains(*k)) {
            if let Err(e) = cache.delete_stored(key).await {
                log::warn!("deleting built package {key} of source {id}: {e}");
            }
        }
    }
    log::info!("source {id} deleted by {}", auth.actor());
    Ok(HttpResponse::NoContent().finish())
}

/// `POST /api/v1/sources/{id}/poll`: queue a poll now. 202, or 503 when
/// background polling is disabled.
pub async fn poll(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    trigger: Option<web::Data<PollTrigger>>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Maintain)
        .await?;
    let source = repo.find_source(id).await?.ok_or_else(not_found)?;
    if !source.enabled {
        return Err(ApiError::Conflict("the source is disabled".into()));
    }
    let Some(trigger) = trigger else {
        return Err(ApiError::Unavailable(
            "background polling is disabled".into(),
        ));
    };
    trigger.request(id);
    log::info!("poll of source {id} queued by {}", auth.actor());
    Ok(HttpResponse::Accepted().json(serde_json::json!({ "queued": true })))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetView {
    id: Uuid,
    name: String,
    format: &'static str,
    size: u64,
    sha256: String,
    download_url: String,
    /// Built by Forgeshelf from a recipe, rather than published on the forge.
    built: bool,
    index: IndexView,
}

/// Where a package's header stands: `pending`, `indexed` (with what the
/// package declares), `failed` (with the error, and when it is retried),
/// or `unsupported` (no parser for the format yet).
#[derive(Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum IndexView {
    Pending,
    Indexed {
        package: String,
        version: String,
        arch: String,
    },
    Failed {
        error: String,
        retry_at: Option<DateTime<Utc>>,
    },
    Unsupported,
}

impl From<IndexState> for IndexView {
    fn from(state: IndexState) -> Self {
        match state {
            IndexState::Pending => Self::Pending,
            IndexState::Indexed(s) => Self::Indexed {
                package: s.name,
                version: s.version,
                arch: s.arch,
            },
            IndexState::Failed { error, retry_at } => Self::Failed { error, retry_at },
        }
    }
}

impl AssetView {
    fn new(a: Asset, index: IndexView) -> Self {
        Self {
            built: a.is_built(),
            id: a.id,
            name: a.name,
            format: a.format.as_str(),
            size: a.size,
            sha256: a.sha256,
            download_url: a.download_url,
            index,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseView {
    id: Uuid,
    tag: String,
    name: Option<String>,
    prerelease: bool,
    published_at: DateTime<Utc>,
    assets: Vec<AssetView>,
}

/// `GET /api/v1/sources/{id}/releases`: stored releases and their package
/// assets, newest first.
pub async fn releases(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<web::Json<Vec<ReleaseView>>, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Read).await?;
    repo.find_source(id).await?.ok_or_else(not_found)?;
    let releases = repo.list_releases(id).await?;

    // Index states of every package, in one query.
    let versions = shelf_formats::parser_versions();
    let keys: Vec<MetaKey> = releases
        .iter()
        .flat_map(|r| &r.assets)
        .filter_map(|a| versions.asset_key(a, id))
        .collect();
    let mut states = repo.index_states(&keys).await?.into_iter();

    let views = releases
        .into_iter()
        .map(|r| ReleaseView {
            id: r.id,
            tag: r.tag,
            name: r.name,
            prerelease: r.prerelease,
            published_at: r.published_at,
            assets: r
                .assets
                .into_iter()
                .map(|a| {
                    // Same order as `keys`: one state per parsed format.
                    let index = match versions.get(a.format) {
                        Some(_) => states.next().map_or(IndexView::Pending, IndexView::from),
                        None => IndexView::Unsupported,
                    };
                    AssetView::new(a, index)
                })
                .collect(),
        })
        .collect();
    Ok(web::Json(views))
}
