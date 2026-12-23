//! `ShelfRepository`.

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
};
use shelf_core::model::{ObjectKind, ShelfFormat, Visibility};
use shelf_core::repository::{PersistenceError, Result, ShelfRepository};
use shelf_core::shelf::{Shelf, ShelfInput, SourceShelf};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::{map_db_err, parse_enum};
use crate::entity::{
    environment, environment_version, grant, group_rule, shelf, shelf_source, signing_key, snapshot,
};

fn from_row(row: shelf::Model) -> Result<Shelf> {
    Ok(Shelf {
        id: row.id,
        format: parse_enum(&row.format)?,
        slug: row.slug,
        name: row.name,
        visibility: parse_enum(&row.visibility)?,
        auto_include: row.auto_include,
        source_id: row.source_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

#[async_trait]
impl ShelfRepository for SeaOrmRepository {
    async fn list_shelves(&self) -> Result<Vec<Shelf>> {
        shelf::Entity::find()
            .order_by_asc(shelf::Column::Format)
            .order_by_asc(shelf::Column::Slug)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(from_row)
            .collect()
    }

    async fn find_shelf(&self, format: ShelfFormat, slug: &str) -> Result<Option<Shelf>> {
        shelf::Entity::find()
            .filter(shelf::Column::Format.eq(format.as_str()))
            .filter(shelf::Column::Slug.eq(slug))
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row)
            .transpose()
    }

    async fn shelf_source_ids(&self, shelf_id: Uuid) -> Result<Vec<Uuid>> {
        Ok(shelf_source::Entity::find()
            .filter(shelf_source::Column::ShelfId.eq(shelf_id))
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| r.source_id)
            .collect())
    }

    async fn set_shelf_visibility(&self, shelf_id: Uuid, visibility: Visibility) -> Result<Shelf> {
        let row = shelf::Entity::find_by_id(shelf_id)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let mut active = row.into_active_model();
        active.visibility = Set(visibility.as_str().to_owned());
        active.updated_at = Set(Utc::now());
        from_row(active.update(self.connection()).await.map_err(map_db_err)?)
    }

    async fn create_shelf(
        &self,
        format: ShelfFormat,
        slug: &str,
        input: ShelfInput,
    ) -> Result<Shelf> {
        let now = Utc::now();
        let txn = self.begin_write().await?;
        let row = shelf::ActiveModel {
            id: Set(Uuid::now_v7()),
            format: Set(format.as_str().to_owned()),
            slug: Set(slug.to_owned()),
            name: Set(input.name),
            visibility: Set(input.visibility.as_str().to_owned()),
            auto_include: Set(input.auto_include),
            source_id: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&txn)
        .await
        .map_err(map_db_err)?;
        set_sources(&txn, row.id, &input.source_ids).await?;
        txn.commit().await.map_err(map_db_err)?;
        from_row(row)
    }

    async fn update_shelf(&self, shelf_id: Uuid, input: ShelfInput) -> Result<Shelf> {
        let txn = self.begin_write().await?;
        let row = shelf::Entity::find_by_id(shelf_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let mut active = row.into_active_model();
        active.name = Set(input.name);
        active.visibility = Set(input.visibility.as_str().to_owned());
        active.auto_include = Set(input.auto_include);
        active.updated_at = Set(Utc::now());
        let row = active.update(&txn).await.map_err(map_db_err)?;
        set_sources(&txn, shelf_id, &input.source_ids).await?;
        txn.commit().await.map_err(map_db_err)?;
        from_row(row)
    }

    async fn sync_source_shelves(
        &self,
        wanted: &[SourceShelf],
        visibility: &(dyn Fn(ShelfFormat) -> Visibility + Send + Sync),
    ) -> Result<(usize, usize)> {
        self.sync_source_shelves_impl(wanted, visibility).await
    }

    async fn delete_shelf(&self, shelf_id: Uuid) -> Result<()> {
        let txn = self.begin_write().await?;
        let envs: Vec<Uuid> = environment::Entity::find()
            .filter(environment::Column::ShelfId.eq(shelf_id))
            .all(&txn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|e| e.id)
            .collect();
        environment_version::Entity::delete_many()
            .filter(environment_version::Column::EnvironmentId.is_in(envs))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        environment::Entity::delete_many()
            .filter(environment::Column::ShelfId.eq(shelf_id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        snapshot::Entity::delete_many()
            .filter(snapshot::Column::ShelfId.eq(shelf_id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        shelf_source::Entity::delete_many()
            .filter(shelf_source::Column::ShelfId.eq(shelf_id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        signing_key::Entity::delete_many()
            .filter(signing_key::Column::ShelfId.eq(shelf_id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        grant::Entity::delete_many()
            .filter(grant::Column::ObjectKind.eq(ObjectKind::Shelf.as_str()))
            .filter(grant::Column::ObjectId.eq(shelf_id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        group_rule::Entity::delete_many()
            .filter(group_rule::Column::ObjectKind.eq(ObjectKind::Shelf.as_str()))
            .filter(group_rule::Column::ObjectId.eq(shelf_id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let done = shelf::Entity::delete_by_id(shelf_id)
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        if done.rows_affected == 0 {
            return Err(PersistenceError::NotFound);
        }
        txn.commit().await.map_err(map_db_err)
    }
}

impl SeaOrmRepository {
    async fn sync_source_shelves_impl(
        &self,
        wanted: &[SourceShelf],
        visibility: &(dyn Fn(ShelfFormat) -> Visibility + Send + Sync),
    ) -> Result<(usize, usize)> {
        let existing: Vec<shelf::Model> = shelf::Entity::find()
            .filter(shelf::Column::SourceId.is_not_null())
            .all(self.connection())
            .await
            .map_err(map_db_err)?;
        let key = |format: &str, source: Uuid| (format.to_owned(), source);
        let wanted_keys: std::collections::HashSet<(String, Uuid)> = wanted
            .iter()
            .map(|w| key(w.format.as_str(), w.source_id))
            .collect();
        let mut deleted = 0;
        for row in &existing {
            let source = row.source_id.expect("filtered on source_id");
            if !wanted_keys.contains(&key(&row.format, source)) {
                self.delete_shelf(row.id).await?;
                deleted += 1;
            }
        }
        let existing_keys: std::collections::HashSet<(String, Uuid)> = existing
            .iter()
            .map(|r| key(&r.format, r.source_id.expect("filtered on source_id")))
            .collect();
        let mut created = 0;
        for w in wanted
            .iter()
            .filter(|w| !existing_keys.contains(&key(w.format.as_str(), w.source_id)))
        {
            // One shelf that cannot be created (its slug taken) must not keep
            // the others from being.
            match self.create_source_shelf(w, visibility(w.format)).await {
                Ok(()) => created += 1,
                Err(e) => log::warn!(
                    "creating the {} shelf {} of source {} failed: {e}",
                    w.format.as_str(),
                    w.slug,
                    w.source_id
                ),
            }
        }
        Ok((created, deleted))
    }

    async fn create_source_shelf(&self, w: &SourceShelf, visibility: Visibility) -> Result<()> {
        let now = Utc::now();
        let txn = self.begin_write().await?;
        let row = shelf::ActiveModel {
            id: Set(Uuid::now_v7()),
            format: Set(w.format.as_str().to_owned()),
            slug: Set(w.slug.clone()),
            name: Set(w.name.clone()),
            visibility: Set(visibility.as_str().to_owned()),
            auto_include: Set(false),
            source_id: Set(Some(w.source_id)),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&txn)
        .await
        .map_err(map_db_err)?;
        set_sources(&txn, row.id, &[w.source_id]).await?;
        txn.commit().await.map_err(map_db_err)
    }
}

/// Replaces the explicit source list of a shelf.
async fn set_sources(
    txn: &sea_orm::DatabaseTransaction,
    shelf_id: Uuid,
    sources: &[Uuid],
) -> Result<()> {
    shelf_source::Entity::delete_many()
        .filter(shelf_source::Column::ShelfId.eq(shelf_id))
        .exec(txn)
        .await
        .map_err(map_db_err)?;
    let mut seen = std::collections::HashSet::new();
    for source in sources.iter().filter(|s| seen.insert(**s)) {
        shelf_source::ActiveModel {
            shelf_id: Set(shelf_id),
            source_id: Set(*source),
        }
        .insert(txn)
        .await
        .map_err(map_db_err)?;
    }
    Ok(())
}
