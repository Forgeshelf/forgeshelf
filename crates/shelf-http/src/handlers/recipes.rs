//! `/api/v1/sources/{id}/recipe`: how Forgeshelf builds a native package
//! from the bare binary a source releases.
//!
//! Read: `read` on the instance (or on the source). Write: an instance
//! administrator, or with `FORGESHELF_RECIPES=maintainers` `maintain` on
//! the source. A recipe builds packages clients install as root: whoever
//! writes one is trusted like an administrator.

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::Serialize;
use shelf_core::access::Object;
use shelf_core::model::GrantLevel;
use shelf_core::recipe::{Recipe, SourceRecipe};
use shelf_core::repository::{PersistenceError, RecipeRepository, SourceRepository};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;
use crate::worker::PollTrigger;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeView {
    #[serde(flatten)]
    recipe: Recipe,
    /// Raised on every change; built packages carry it as their revision.
    revision: u32,
    updated_at: DateTime<Utc>,
    /// Whether the caller may change it (`FORGESHELF_RECIPES`).
    editable: bool,
    /// What the recipe may get wrong without being invalid.
    warnings: Vec<WarningView>,
}

/// What a recipe may get wrong without being invalid. Codes the front
/// translates, with their parameters.
#[derive(Serialize)]
#[serde(
    tag = "code",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WarningView {
    /// Debian, Ubuntu or Fedora ship a package of this name.
    DistributionPackage { name: String },
    /// Other sources publish a package of this name: those the caller may
    /// read, and how many others.
    OtherSources {
        name: String,
        sources: Vec<String>,
        hidden: usize,
    },
    /// The upstream checks do not tie the files to the release's tag.
    ChecksNotBoundToTag,
}

async fn warnings(
    repo: &SeaOrmRepository,
    auth: &AuthUser,
    rbac: &Rbac,
    recipe: &Recipe,
    id: Uuid,
) -> Result<Vec<WarningView>, ApiError> {
    let name = recipe.package_name.clone();
    let mut warnings = Vec::new();
    if shelf_core::recipe::distribution_package(&name) {
        warnings.push(WarningView::DistributionPackage { name: name.clone() });
    }
    if recipe.verify.as_ref().is_some_and(|v| !v.bound_to_tag()) {
        warnings.push(WarningView::ChecksNotBoundToTag);
    }
    let others = repo.sources_publishing(&name, id).await?;
    if !others.is_empty() {
        // Only the sources the caller may read are named.
        let mut sources = Vec::new();
        let mut hidden = 0;
        for (other, label) in others {
            if auth
                .require(rbac, &scope(other), GrantLevel::Read)
                .await
                .is_ok()
            {
                sources.push(label);
            } else {
                hidden += 1;
            }
        }
        warnings.push(WarningView::OtherSources {
            name,
            sources,
            hidden,
        });
    }
    Ok(warnings)
}

async fn view(
    repo: &SeaOrmRepository,
    auth: &AuthUser,
    rbac: &Rbac,
    stored: SourceRecipe,
    editable: bool,
) -> Result<RecipeView, ApiError> {
    let warnings = warnings(repo, auth, rbac, &stored.recipe, stored.source_id).await?;
    Ok(RecipeView {
        recipe: stored.recipe,
        revision: stored.revision,
        updated_at: stored.updated_at,
        editable,
        warnings,
    })
}

fn scope(id: Uuid) -> [Object; 2] {
    [Object::Source(id), Object::Instance]
}

/// Who writes recipes (`FORGESHELF_RECIPES`): instance administrators by
/// default, or the maintainers of each source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecipeAccess {
    pub maintainers: bool,
}

pub(crate) async fn require_writer(
    auth: &AuthUser,
    rbac: &Rbac,
    access: Option<web::Data<RecipeAccess>>,
    id: Uuid,
) -> Result<(), ApiError> {
    if access.is_some_and(|a| a.maintainers) {
        auth.require(rbac, &scope(id), GrantLevel::Maintain).await
    } else {
        auth.require(rbac, &[Object::Instance], GrantLevel::Admin)
            .await
    }
}

fn no_source() -> ApiError {
    ApiError::not_found("source not found")
}

fn no_recipe() -> ApiError {
    ApiError::not_found("this source has no recipe")
}

/// `GET /api/v1/sources/{id}/recipe`
pub async fn get(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    access: Option<web::Data<RecipeAccess>>,
    id: web::Path<Uuid>,
) -> Result<web::Json<RecipeView>, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Read).await?;
    repo.find_source(id).await?.ok_or_else(no_source)?;
    let recipe = repo.find_recipe(id).await?.ok_or_else(no_recipe)?;
    let editable = require_writer(&auth, &rbac, access, id).await.is_ok();
    Ok(web::Json(
        view(&repo, &auth, &rbac, recipe, editable).await?,
    ))
}

/// `GET /api/v1/sources/{id}/recipe/access`: whether the caller may write
/// the recipe of this source, before there is one.
pub async fn access(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    access: Option<web::Data<RecipeAccess>>,
    id: web::Path<Uuid>,
) -> Result<web::Json<serde_json::Value>, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Read).await?;
    repo.find_source(id).await?.ok_or_else(no_source)?;
    let editable = require_writer(&auth, &rbac, access, id).await.is_ok();
    Ok(web::Json(serde_json::json!({ "editable": editable })))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewView {
    /// The recipe as it would be stored (trimmed, normalized).
    recipe: Recipe,
    /// The tag the versions come from: the newest kept release, if any.
    tag: Option<String>,
    preview: shelf_formats::recipe_preview::RecipePreview,
    warnings: Vec<WarningView>,
}

/// `POST /api/v1/sources/{id}/recipe/preview`: what a recipe would build,
/// without saving it. 400 with the reason when it is invalid.
pub async fn preview(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
    body: web::Json<Recipe>,
) -> Result<web::Json<PreviewView>, ApiError> {
    use shelf_core::repository::ReleaseRepository;
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Read).await?;
    let source = repo.find_source(id).await?.ok_or_else(no_source)?;
    let recipe = checked(body.into_inner())?;
    check_forge(&repo, &source, &recipe).await?;
    let releases = repo.list_releases(id).await?;
    let tag =
        shelf_core::shelf::kept_releases(&source, &releases, source.rules.include_prereleases)
            .next()
            .map(|r| r.tag.clone());
    // The revision it would get if saved now.
    let revision = repo.next_revision(id, &recipe).await?;
    let upstream = shelf_core::recipe::upstream_version(tag.as_deref().unwrap_or("1.0.0"));
    let preview = shelf_formats::recipe_preview::preview(
        &recipe,
        &upstream,
        revision,
        &format!("{}/{}", source.owner, source.repo),
    );
    let warnings = warnings(&repo, &auth, &rbac, &recipe, id).await?;
    Ok(web::Json(PreviewView {
        recipe,
        tag,
        preview,
        warnings,
    }))
}

#[derive(Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BuildStatusView {
    Built {
        name: String,
    },
    Failed {
        error: String,
        retry_at: DateTime<Utc>,
    },
    Pending,
    Skipped {
        reason: SkipReasonView,
    },
}

/// Why a package is not built: a code the front translates, with its
/// parameters.
#[derive(Serialize)]
#[serde(
    tag = "code",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SkipReasonView {
    SourceDisabled,
    NoFormat,
    VersionAgain { version: String, newer: String },
    VersionPublished { version: String, by: String },
    VersionKept { version: String, from: String },
    ArchitectureNotKept,
    NoAsset,
    SeveralAssets { assets: Vec<String> },
    NoRpmArchitecture,
    NoArchArchitecture,
    NoAlpineArchitecture,
    InvalidRecipe { error: String },
}

impl From<shelf_sync::SkipReason> for SkipReasonView {
    fn from(r: shelf_sync::SkipReason) -> Self {
        use shelf_sync::SkipReason as R;
        match r {
            R::SourceDisabled => Self::SourceDisabled,
            R::NoFormat => Self::NoFormat,
            R::VersionAgain { version, newer } => Self::VersionAgain { version, newer },
            R::VersionPublished { version, by } => Self::VersionPublished { version, by },
            R::VersionKept { version, from } => Self::VersionKept { version, from },
            R::ArchitectureNotKept => Self::ArchitectureNotKept,
            R::NoAsset => Self::NoAsset,
            R::SeveralAssets { assets } => Self::SeveralAssets { assets },
            R::NoRpmArchitecture => Self::NoRpmArchitecture,
            R::NoArchArchitecture => Self::NoArchArchitecture,
            R::NoAlpineArchitecture => Self::NoAlpineArchitecture,
            R::InvalidRecipe { error } => Self::InvalidRecipe { error },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildView {
    release_id: Uuid,
    tag: String,
    architecture: String,
    format: Option<&'static str>,
    input: Option<String>,
    #[serde(flatten)]
    status: BuildStatusView,
}

impl From<shelf_sync::BuildState> for BuildView {
    fn from(s: shelf_sync::BuildState) -> Self {
        use shelf_sync::BuildStatus as S;
        Self {
            release_id: s.release_id,
            tag: s.tag,
            architecture: s.architecture,
            format: s.format.map(|f| f.as_str()),
            input: s.input,
            status: match s.status {
                S::Built { name } => BuildStatusView::Built { name },
                S::Failed { error, retry_at } => BuildStatusView::Failed { error, retry_at },
                S::Pending => BuildStatusView::Pending,
                S::Skipped { reason } => BuildStatusView::Skipped {
                    reason: reason.into(),
                },
            },
        }
    }
}

/// `GET /api/v1/sources/{id}/builds`: where each package of the source's
/// recipe stands, per kept release, architecture and format.
pub async fn builds(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    builder: web::Data<shelf_sync::Builder>,
    id: web::Path<Uuid>,
) -> Result<web::Json<Vec<BuildView>>, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Read).await?;
    repo.find_source(id).await?.ok_or_else(no_source)?;
    let states = builder
        .build_states(id, Utc::now())
        .await
        .map_err(ApiError::Internal)?;
    Ok(web::Json(states.into_iter().map(BuildView::from).collect()))
}

/// `POST /api/v1/sources/{id}/builds/retry`: forget the failed builds of
/// the source and build again now. 202.
pub async fn retry(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    builder: web::Data<shelf_sync::Builder>,
    index: Option<web::Data<crate::worker::IndexTrigger>>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Maintain)
        .await?;
    repo.find_source(id).await?.ok_or_else(no_source)?;
    let forgotten = builder.retry(id, Utc::now());
    if let Some(index) = index {
        index.request();
    }
    log::info!("builds of source {id} retried by {}", auth.actor());
    Ok(HttpResponse::Accepted().json(serde_json::json!({ "retried": forgotten })))
}

/// `PUT /api/v1/sources/{id}/recipe`: create or replace the recipe. A
/// change raises its revision and polls the source again, to keep the
/// assets it now wants; packages are built in the background.
pub async fn put(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    trigger: Option<web::Data<PollTrigger>>,
    access: Option<web::Data<RecipeAccess>>,
    id: web::Path<Uuid>,
    body: web::Json<Recipe>,
) -> Result<web::Json<RecipeView>, ApiError> {
    let id = id.into_inner();
    require_writer(&auth, &rbac, access, id).await?;
    let recipe = checked(body.into_inner())?;
    if let Some(source) = repo.find_source(id).await? {
        check_forge(&repo, &source, &recipe).await?;
    }
    let before = repo.find_recipe(id).await?.map(|r| r.revision);
    let stored = repo.set_recipe(id, recipe).await.map_err(|e| match e {
        PersistenceError::NotFound => no_source(),
        other => other.into(),
    })?;
    if before != Some(stored.revision) {
        log::info!(
            "recipe of source {id} set to revision {} by {}",
            stored.revision,
            auth.actor()
        );
        let enabled = repo.find_source(id).await?.is_some_and(|s| s.enabled);
        if let Some(trigger) = trigger.filter(|_| enabled) {
            trigger.request(id);
        }
    }
    Ok(web::Json(view(&repo, &auth, &rbac, stored, true).await?))
}

/// `DELETE /api/v1/sources/{id}/recipe`: 204. Its packages stop being
/// published, and are deleted once no kept snapshot lists them.
pub async fn delete(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    access: Option<web::Data<RecipeAccess>>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    let id = id.into_inner();
    require_writer(&auth, &rbac, access, id).await?;
    repo.find_source(id).await?.ok_or_else(no_source)?;
    if !repo.delete_recipe(id).await? {
        return Err(no_recipe());
    }
    log::info!("recipe of source {id} deleted by {}", auth.actor());
    Ok(HttpResponse::NoContent().finish())
}

/// A valid recipe, its upstream keys included.
fn checked(recipe: Recipe) -> Result<Recipe, ApiError> {
    let recipe = recipe.validated().map_err(|e| ApiError::BadRequest(e.0))?;
    if let Some(verify) = &recipe.verify {
        shelf_signing::upstream::check_keys(verify)
            .map_err(|e| ApiError::BadRequest(format!("verify: {}", e.0)))?;
    }
    Ok(recipe)
}

/// Attestations live on GitHub: refused for a source on another forge.
async fn check_forge(
    repo: &SeaOrmRepository,
    source: &shelf_core::source::Source,
    recipe: &Recipe,
) -> Result<(), ApiError> {
    let attested = recipe
        .verify
        .as_ref()
        .is_some_and(|v| v.attestation.is_some());
    if attested && source.forge_id != repo.forge_id(shelf_core::model::ForgeKind::Github).await? {
        return Err(ApiError::BadRequest(
            "verify.attestation needs a GitHub source".into(),
        ));
    }
    Ok(())
}
