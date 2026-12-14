//! `/api/v1/sources/{id}/recipe`: how Forgeshelf builds a native package
//! from the bare binary a source releases.
//!
//! Read: `read` on the instance (or on the source). Write: `maintain`.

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
}

impl From<SourceRecipe> for RecipeView {
    fn from(r: SourceRecipe) -> Self {
        Self {
            recipe: r.recipe,
            revision: r.revision,
            updated_at: r.updated_at,
        }
    }
}

fn scope(id: Uuid) -> [Object; 2] {
    [Object::Source(id), Object::Instance]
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
    id: web::Path<Uuid>,
) -> Result<web::Json<RecipeView>, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Read).await?;
    repo.find_source(id).await?.ok_or_else(no_source)?;
    let recipe = repo.find_recipe(id).await?.ok_or_else(no_recipe)?;
    Ok(web::Json(recipe.into()))
}

/// `PUT /api/v1/sources/{id}/recipe`: create or replace the recipe. A
/// change raises its revision and polls the source again, to keep the
/// assets it now wants; packages are built in the background.
pub async fn put(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    trigger: Option<web::Data<PollTrigger>>,
    id: web::Path<Uuid>,
    body: web::Json<Recipe>,
) -> Result<web::Json<RecipeView>, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Maintain)
        .await?;
    let recipe = body
        .into_inner()
        .validated()
        .map_err(|e| ApiError::BadRequest(e.0))?;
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
    Ok(web::Json(stored.into()))
}

/// `DELETE /api/v1/sources/{id}/recipe`: 204. Its packages stop being
/// published, and are deleted once no kept snapshot lists them.
pub async fn delete(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    let id = id.into_inner();
    auth.require(&rbac, &scope(id), GrantLevel::Maintain)
        .await?;
    repo.find_source(id).await?.ok_or_else(no_source)?;
    if !repo.delete_recipe(id).await? {
        return Err(no_recipe());
    }
    log::info!("recipe of source {id} deleted by {}", auth.actor());
    Ok(HttpResponse::NoContent().finish())
}
