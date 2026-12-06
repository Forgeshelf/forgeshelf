//! `CacheRepository`: the index of the lazy binary cache.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::{Expr, ExprTrait, OnConflict};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use shelf_core::cache::CacheEntry;
use shelf_core::repository::{CacheRepository, Result};

use crate::SeaOrmRepository;
use crate::db::map_db_err;
use crate::entity::cache_entry;

fn from_row(row: cache_entry::Model) -> CacheEntry {
    CacheEntry {
        sha256: row.sha256,
        size: u64::try_from(row.size).unwrap_or(0),
        storage_key: row.storage_key,
        created_at: row.created_at,
        last_access_at: row.last_access_at,
        hit_count: u64::try_from(row.hit_count).unwrap_or(0),
    }
}

#[async_trait]
impl CacheRepository for SeaOrmRepository {
    async fn find_cache_entry(&self, sha256: &str) -> Result<Option<CacheEntry>> {
        Ok(cache_entry::Entity::find_by_id(sha256.to_owned())
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row))
    }

    async fn list_cache_entries(&self) -> Result<Vec<CacheEntry>> {
        Ok(cache_entry::Entity::find()
            .order_by_asc(cache_entry::Column::LastAccessAt)
            .order_by_asc(cache_entry::Column::Sha256)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(from_row)
            .collect())
    }

    async fn commit_cache_entry(
        &self,
        sha256: &str,
        size: u64,
        storage_key: &str,
        at: DateTime<Utc>,
    ) -> Result<CacheEntry> {
        cache_entry::Entity::insert(cache_entry::ActiveModel {
            sha256: Set(sha256.to_owned()),
            size: Set(i64::try_from(size).unwrap_or(i64::MAX)),
            storage_key: Set(storage_key.to_owned()),
            created_at: Set(at),
            last_access_at: Set(at),
            hit_count: Set(0),
        })
        .on_conflict(
            OnConflict::column(cache_entry::Column::Sha256)
                .update_columns([
                    cache_entry::Column::Size,
                    cache_entry::Column::StorageKey,
                    cache_entry::Column::LastAccessAt,
                ])
                .to_owned(),
        )
        .exec(self.connection())
        .await
        .map_err(map_db_err)?;
        Ok(self
            .find_cache_entry(sha256)
            .await?
            .expect("entry just written"))
    }

    async fn record_cache_hit(&self, sha256: &str, at: DateTime<Utc>) -> Result<()> {
        cache_entry::Entity::update_many()
            .col_expr(cache_entry::Column::LastAccessAt, Expr::value(at))
            .col_expr(
                cache_entry::Column::HitCount,
                Expr::col(cache_entry::Column::HitCount).add(1),
            )
            .filter(cache_entry::Column::Sha256.eq(sha256))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(())
    }

    async fn delete_cache_entry(&self, sha256: &str) -> Result<()> {
        cache_entry::Entity::delete_by_id(sha256.to_owned())
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(())
    }
}
