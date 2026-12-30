//! `RecipeRepository`: recipes and the packages built from them.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QuerySelect,
};
use shelf_core::recipe::{BUILT_PREFIX, Recipe, SourceRecipe, parse_built_id};
use shelf_core::release::{Asset, AssetData};
use shelf_core::repository::{
    BuiltAsset, PersistenceError, RecipeRepository, Result, VersionClaim,
};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::map_db_err;
use crate::entity::{asset, package_meta, recipe, release, source};
use crate::repository::{asset_from_row, new_asset_row, version_claims};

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

/// The highest revision of the packages built for a source, 0 if none.
async fn last_built_revision<C: sea_orm::ConnectionTrait>(db: &C, source_id: Uuid) -> Result<i32> {
    let releases: Vec<Uuid> = release::Entity::find()
        .select_only()
        .column(release::Column::Id)
        .filter(release::Column::SourceId.eq(source_id))
        .into_tuple()
        .all(db)
        .await
        .map_err(map_db_err)?;
    let mut last = 0;
    for ids in releases.chunks(500) {
        let built: Vec<String> = asset::Entity::find()
            .select_only()
            .column(asset::Column::ForgeAssetId)
            .filter(asset::Column::ReleaseId.is_in(ids.iter().copied()))
            .filter(asset::Column::ForgeAssetId.starts_with(BUILT_PREFIX))
            .into_tuple()
            .all(db)
            .await
            .map_err(map_db_err)?;
        last = built
            .iter()
            .filter_map(|id| parse_built_id(id))
            .map(|id| i32::try_from(id.revision).unwrap_or(i32::MAX))
            .fold(last, i32::max);
    }
    Ok(last)
}

/// The revision after `last` (the recipe's) and `built` (the highest of
/// its packages still stored): a revision is never reused.
fn next_revision(last: i32, built: i32) -> i32 {
    last.max(built).saturating_add(1)
}

fn to_json(recipe: &Recipe) -> Result<serde_json::Value> {
    serde_json::to_value(recipe).map_err(|e| PersistenceError::Mapping(format!("recipe: {e}")))
}

#[async_trait]
impl RecipeRepository for SeaOrmRepository {
    async fn find_recipe(&self, source_id: Uuid) -> Result<Option<SourceRecipe>> {
        recipe::Entity::find_by_id(source_id)
            .filter(recipe::Column::DeletedAt.is_null())
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row)
            .transpose()
    }

    async fn recipe_updated_at(&self, source_id: Uuid) -> Result<Option<chrono::DateTime<Utc>>> {
        recipe::Entity::find_by_id(source_id)
            .select_only()
            .column(recipe::Column::UpdatedAt)
            .filter(recipe::Column::DeletedAt.is_null())
            .into_tuple()
            .one(self.connection())
            .await
            .map_err(map_db_err)
    }

    async fn list_recipes(&self) -> Result<Vec<SourceRecipe>> {
        recipe::Entity::find()
            .filter(recipe::Column::DeletedAt.is_null())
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
        // A recipe set again after its removal carries on after its last
        // revision (and after any package still stored), never reusing one.
        let row = match existing {
            Some(row) if row.deleted_at.is_none() && row.recipe == json => row,
            Some(row) => {
                let built = last_built_revision(&txn, source_id).await?;
                let revision = next_revision(row.revision, built);
                let valid = serde_json::from_value::<Recipe>(row.recipe.clone())
                    .is_ok_and(|r| r.validated().is_ok());
                let mut active: recipe::ActiveModel = row.clone().into();
                active.recipe = Set(json);
                active.revision = Set(revision);
                if !valid {
                    // What it built may claim a name or path since
                    // reserved: only rebuilds are published.
                    active.published_from = Set(revision);
                }
                active.updated_at = Set(Utc::now());
                active.deleted_at = Set(None);
                active.update(&txn).await.map_err(map_db_err)?
            }
            None => recipe::ActiveModel {
                source_id: Set(source_id),
                recipe: Set(json),
                revision: Set(next_revision(
                    0,
                    last_built_revision(&txn, source_id).await?,
                )),
                updated_at: Set(Utc::now()),
                deleted_at: Set(None),
                published_from: Set(0),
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
        // Marked, not deleted: the revision must survive.
        let marked = recipe::Entity::update_many()
            .col_expr(recipe::Column::DeletedAt, Expr::value(Utc::now()))
            .filter(recipe::Column::SourceId.eq(source_id))
            .filter(recipe::Column::DeletedAt.is_null())
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(marked.rows_affected > 0)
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

    async fn version_claims(&self, source_id: Uuid) -> Result<Vec<VersionClaim>> {
        let db = self.connection();
        let releases: Vec<(Uuid, String)> = release::Entity::find()
            .select_only()
            .column(release::Column::Id)
            .column(release::Column::Tag)
            .filter(release::Column::SourceId.eq(source_id))
            .filter(crate::repository::not_moved())
            .into_tuple()
            .all(db)
            .await
            .map_err(map_db_err)?;
        let tags: HashMap<Uuid, &str> = releases.iter().map(|(id, t)| (*id, t.as_str())).collect();
        let mut assets = Vec::new();
        for ids in releases.chunks(500) {
            assets.extend(
                asset::Entity::find()
                    .filter(asset::Column::ReleaseId.is_in(ids.iter().map(|(id, _)| *id)))
                    .all(db)
                    .await
                    .map_err(map_db_err)?,
            );
        }
        Ok(version_claims(&tags, &assets)
            .into_iter()
            .map(
                |((format, architecture, version, revision), claim)| VersionClaim {
                    format,
                    architecture,
                    version,
                    revision,
                    release_id: claim.release_id,
                    asset_id: claim.asset_id,
                    tag: tags[&claim.release_id].to_owned(),
                },
            )
            .collect())
    }

    async fn list_built_assets(&self) -> Result<Vec<BuiltAsset>> {
        let db = self.connection();
        // LIKE ignores case on SQLite: check the prefix exactly.
        let rows: Vec<asset::Model> = asset::Entity::find()
            .filter(asset::Column::ForgeAssetId.starts_with(BUILT_PREFIX))
            .all(db)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .filter(|r| r.forge_asset_id.starts_with(BUILT_PREFIX))
            .collect();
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

    async fn sources_publishing(&self, name: &str, except: Uuid) -> Result<Vec<(Uuid, String)>> {
        let db = self.connection();
        // A header is its source's: another source with the same digest
        // does not publish that name.
        let rows: Vec<(String, String)> = package_meta::Entity::find()
            .select_only()
            .column(package_meta::Column::Sha256)
            .column(package_meta::Column::Scope)
            .filter(package_meta::Column::PackageName.eq(name))
            .filter(package_meta::Column::Format.is_in(["deb", "rpm"]))
            .into_tuple()
            .all(db)
            .await
            .map_err(map_db_err)?;
        let mut by_source: std::collections::BTreeMap<Uuid, Vec<String>> =
            std::collections::BTreeMap::new();
        for (sha, scope) in rows {
            if let Ok(source) = scope.parse::<Uuid>()
                && source != except
            {
                by_source.entry(source).or_default().push(sha);
            }
        }
        let mut sources = std::collections::BTreeSet::new();
        for (source_id, shas) in by_source {
            let releases: Vec<Uuid> = release::Entity::find()
                .select_only()
                .column(release::Column::Id)
                .filter(release::Column::SourceId.eq(source_id))
                .filter(release::Column::RemovedAt.is_null())
                .into_tuple()
                .all(db)
                .await
                .map_err(map_db_err)?;
            let mut published = false;
            'search: for ids in releases.chunks(500) {
                for chunk in shas.chunks(500) {
                    published = asset::Entity::find()
                        .filter(asset::Column::ReleaseId.is_in(ids.to_vec()))
                        .filter(asset::Column::Sha256.is_in(chunk.to_vec()))
                        .count(db)
                        .await
                        .map_err(map_db_err)?
                        > 0;
                    if published {
                        break 'search;
                    }
                }
            }
            if !published {
                continue;
            }
            if let Some(src) = source::Entity::find_by_id(source_id)
                .one(db)
                .await
                .map_err(map_db_err)?
            {
                sources.insert((format!("{}/{}", src.owner, src.repo), src.id));
            }
        }
        Ok(sources.into_iter().map(|(name, id)| (id, name)).collect())
    }

    async fn next_revision(&self, source_id: Uuid, wanted: &Recipe) -> Result<u32> {
        let db = self.connection();
        let existing = recipe::Entity::find_by_id(source_id)
            .one(db)
            .await
            .map_err(map_db_err)?;
        let json = to_json(wanted)?;
        let revision = match existing {
            Some(row) if row.deleted_at.is_none() && row.recipe == json => row.revision,
            Some(row) => next_revision(row.revision, last_built_revision(db, source_id).await?),
            None => next_revision(0, last_built_revision(db, source_id).await?),
        };
        u32::try_from(revision).map_err(|_| PersistenceError::Mapping("negative revision".into()))
    }
}
