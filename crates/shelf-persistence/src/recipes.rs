//! `RecipeRepository`: recipes and the packages built from them.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QuerySelect,
};
use shelf_core::recipe::{BUILT_PREFIX, Recipe, SourceRecipe};
use shelf_core::release::{Asset, AssetData};
use shelf_core::repository::{BuiltAsset, PersistenceError, RecipeRepository, Result};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::map_db_err;
use crate::entity::{asset, recipe, release, source};
use crate::repository::{asset_from_row, new_asset_row};

/// Start of the `forge_asset_id` of the packages built with `revision`.
pub(crate) fn built_asset_prefix(revision: i32) -> String {
    format!("{BUILT_PREFIX}{revision}:")
}

fn from_row(row: recipe::Model) -> Result<SourceRecipe> {
    Ok(SourceRecipe {
        source_id: row.source_id,
        recipe: serde_json::from_value(row.recipe)
            .map_err(|e| PersistenceError::Mapping(format!("recipe: {e}")))?,
        revision: u32::try_from(row.revision)
            .map_err(|_| PersistenceError::Mapping("negative recipe revision".into()))?,
        updated_at: row.updated_at,
    })
}

fn to_json(recipe: &Recipe) -> Result<serde_json::Value> {
    serde_json::to_value(recipe).map_err(|e| PersistenceError::Mapping(format!("recipe: {e}")))
}

#[async_trait]
impl RecipeRepository for SeaOrmRepository {
    async fn find_recipe(&self, source_id: Uuid) -> Result<Option<SourceRecipe>> {
        recipe::Entity::find_by_id(source_id)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row)
            .transpose()
    }

    async fn list_recipes(&self) -> Result<Vec<SourceRecipe>> {
        recipe::Entity::find()
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(from_row)
            .collect()
    }

    async fn set_recipe(&self, source_id: Uuid, wanted: Recipe) -> Result<SourceRecipe> {
        let txn = self.begin_write().await?;
        let Some(src) = source::Entity::find_by_id(source_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
        else {
            return Err(PersistenceError::NotFound);
        };
        let existing = recipe::Entity::find_by_id(source_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?;
        let json = to_json(&wanted)?;
        let row = match existing {
            Some(row) if row.recipe == json => row,
            Some(row) => {
                let mut active: recipe::ActiveModel = row.clone().into();
                active.recipe = Set(json);
                active.revision = Set(row.revision.saturating_add(1));
                active.updated_at = Set(Utc::now());
                active.update(&txn).await.map_err(map_db_err)?
            }
            None => recipe::ActiveModel {
                source_id: Set(source_id),
                recipe: Set(json),
                revision: Set(1),
                updated_at: Set(Utc::now()),
            }
            .insert(&txn)
            .await
            .map_err(map_db_err)?,
        };
        if src.etag.is_some() {
            // The assets kept at the last poll followed the old recipe.
            let mut active: source::ActiveModel = src.into();
            active.etag = Set(None);
            active.update(&txn).await.map_err(map_db_err)?;
        }
        txn.commit().await.map_err(map_db_err)?;
        from_row(row)
    }

    async fn delete_recipe(&self, source_id: Uuid) -> Result<bool> {
        let deleted = recipe::Entity::delete_by_id(source_id)
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(deleted.rows_affected > 0)
    }

    async fn record_built_asset(&self, release_id: Uuid, data: AssetData) -> Result<Asset> {
        if !data.forge_asset_id.starts_with(BUILT_PREFIX) {
            return Err(PersistenceError::Mapping(
                "a built package needs a built asset id".into(),
            ));
        }
        let txn = self.begin_write().await?;
        // A rebuild of the same input with the same revision replaces it.
        asset::Entity::delete_many()
            .filter(asset::Column::ReleaseId.eq(release_id))
            .filter(asset::Column::ForgeAssetId.eq(data.forge_asset_id.as_str()))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let row = new_asset_row(release_id, &data)
            .insert(&txn)
            .await
            .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        asset_from_row(row)
    }

    async fn list_built_assets(&self) -> Result<Vec<BuiltAsset>> {
        let db = self.connection();
        let rows = asset::Entity::find()
            .filter(asset::Column::ForgeAssetId.starts_with(BUILT_PREFIX))
            .all(db)
            .await
            .map_err(map_db_err)?;
        let release_ids: Vec<Uuid> = rows.iter().map(|r| r.release_id).collect();
        let mut sources: HashMap<Uuid, Uuid> = HashMap::new();
        for ids in release_ids.chunks(500) {
            sources.extend(
                release::Entity::find()
                    .select_only()
                    .column(release::Column::Id)
                    .column(release::Column::SourceId)
                    .filter(release::Column::Id.is_in(ids.iter().copied()))
                    .into_tuple::<(Uuid, Uuid)>()
                    .all(db)
                    .await
                    .map_err(map_db_err)?,
            );
        }
        rows.into_iter()
            .filter_map(|row| {
                let source_id = *sources.get(&row.release_id)?;
                let release_id = row.release_id;
                Some(asset_from_row(row).map(|asset| BuiltAsset {
                    source_id,
                    release_id,
                    asset,
                }))
            })
            .collect()
    }

    async fn delete_built_asset(&self, asset_id: Uuid) -> Result<()> {
        let txn = self.begin_write().await?;
        let Some(row) = asset::Entity::find_by_id(asset_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
        else {
            return Ok(());
        };
        if !row.forge_asset_id.starts_with(BUILT_PREFIX) {
            return Err(PersistenceError::Mapping(
                "only built packages are deleted this way".into(),
            ));
        }
        asset::Entity::delete_by_id(asset_id)
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        // A release gone from the forge goes with its last built package.
        let removed = release::Entity::find_by_id(row.release_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .is_some_and(|r| r.removed_at.is_some());
        if removed {
            let left = asset::Entity::find()
                .filter(asset::Column::ReleaseId.eq(row.release_id))
                .count(&txn)
                .await
                .map_err(map_db_err)?;
            if left == 0 {
                release::Entity::delete_by_id(row.release_id)
                    .exec(&txn)
                    .await
                    .map_err(map_db_err)?;
            }
        }
        txn.commit().await.map_err(map_db_err)
    }
}
