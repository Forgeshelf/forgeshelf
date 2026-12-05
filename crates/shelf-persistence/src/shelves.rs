//! `ShelfRepository`.

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
};
use shelf_core::model::{ShelfFormat, Visibility};
use shelf_core::repository::{PersistenceError, Result, ShelfRepository};
use shelf_core::shelf::Shelf;
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::{map_db_err, parse_enum};
use crate::entity::{shelf, shelf_source};

fn from_row(row: shelf::Model) -> Result<Shelf> {
    Ok(Shelf {
        id: row.id,
        format: parse_enum(&row.format)?,
        slug: row.slug,
        name: row.name,
        visibility: parse_enum(&row.visibility)?,
        auto_include: row.auto_include,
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
}
