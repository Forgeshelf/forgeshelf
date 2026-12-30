//! `CacheRepository`: the index of the lazy binary cache, and the origins
//! that verified each file.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::{
    Expr, ExprTrait, Func, IntoColumnRef, Query, SelectStatement, SimpleExpr,
};
use sea_orm::{
    ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
};
use shelf_core::cache::{CacheEntry, CacheOrigin};
use shelf_core::repository::{CacheRepository, PersistenceError, Result};

use crate::SeaOrmRepository;
use crate::db::map_db_err;
use crate::entity::{cache_entry, cache_proof, source};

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

/// The proofs of the entry being filtered.
fn proofs() -> SelectStatement {
    Query::select()
        .expr(Expr::val(1))
        .from(cache_proof::Entity)
        .and_where(
            Expr::col((cache_proof::Entity, cache_proof::Column::Sha256))
                .equals((cache_entry::Entity, cache_entry::Column::Sha256)),
        )
        .to_owned()
}

/// `column` in lower case: owners and repositories match whatever the case
/// (see `same_repository`), and names are ASCII.
fn lower(column: impl IntoColumnRef) -> SimpleExpr {
    Expr::expr(Func::lower(Expr::col(column)))
}

async fn insert_proof(
    txn: &DatabaseTransaction,
    sha256: &str,
    origin: &CacheOrigin,
    at: DateTime<Utc>,
) -> Result<()> {
    cache_proof::Entity::insert(cache_proof::ActiveModel {
        sha256: Set(sha256.to_owned()),
        forge_id: Set(origin.forge_id),
        owner: Set(origin.owner.clone()),
        repo: Set(origin.repo.clone()),
        created_at: Set(at),
    })
    .on_conflict_do_nothing_on([
        cache_proof::Column::Sha256,
        cache_proof::Column::ForgeId,
        cache_proof::Column::Owner,
        cache_proof::Column::Repo,
    ])
    .exec_without_returning(txn)
    .await
    .map_err(map_db_err)?;
    Ok(())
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

    async fn find_proven_cache_entry(
        &self,
        sha256: &str,
        origin: &CacheOrigin,
    ) -> Result<Option<CacheEntry>> {
        let Some(proof) = cache_proof::Entity::find()
            .filter(cache_proof::Column::Sha256.eq(sha256))
            .filter(cache_proof::Column::ForgeId.eq(origin.forge_id))
            .filter(lower(cache_proof::Column::Owner).eq(origin.owner.to_ascii_lowercase()))
            .filter(lower(cache_proof::Column::Repo).eq(origin.repo.to_ascii_lowercase()))
            .order_by_asc(cache_proof::Column::CreatedAt)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
        else {
            return Ok(None);
        };
        Ok(cache_entry::Entity::find_by_id(sha256.to_owned())
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(|row| CacheEntry {
                created_at: proof.created_at,
                ..from_row(row)
            }))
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

    async fn list_unproven_cache_entries(&self) -> Result<Vec<CacheEntry>> {
        Ok(cache_entry::Entity::find()
            .filter(Expr::not_exists(proofs()))
            .order_by_asc(cache_entry::Column::LastAccessAt)
            .order_by_asc(cache_entry::Column::Sha256)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(from_row)
            .collect())
    }

    async fn list_cache_proofs(&self, sha256s: &[String]) -> Result<Vec<(String, CacheOrigin)>> {
        let mut out = Vec::new();
        for chunk in sha256s.chunks(500) {
            let rows = cache_proof::Entity::find()
                .filter(cache_proof::Column::Sha256.is_in(chunk.iter().cloned()))
                .order_by_asc(cache_proof::Column::CreatedAt)
                .all(self.connection())
                .await
                .map_err(map_db_err)?;
            out.extend(rows.into_iter().map(|p| {
                (
                    p.sha256,
                    CacheOrigin {
                        forge_id: p.forge_id,
                        owner: p.owner,
                        repo: p.repo,
                    },
                )
            }));
        }
        Ok(out)
    }

    async fn commit_cache_entry(
        &self,
        sha256: &str,
        size: u64,
        storage_key: &str,
        origin: &CacheOrigin,
        at: DateTime<Utc>,
    ) -> Result<CacheEntry> {
        // The entry and its proof together: an entry is never left unproven
        // by a download that verified it. The entry is locked (shared)
        // before its proof is added: an eviction of the unproven entry
        // either waits and sees the proof, or deletes it first, and the
        // entry is then gone.
        let txn = self.begin_write_read_committed().await?;
        cache_entry::Entity::insert(cache_entry::ActiveModel {
            sha256: Set(sha256.to_owned()),
            size: Set(i64::try_from(size).unwrap_or(i64::MAX)),
            storage_key: Set(storage_key.to_owned()),
            created_at: Set(at),
            last_access_at: Set(at),
            hit_count: Set(0),
        })
        .on_conflict_do_nothing_on([cache_entry::Column::Sha256])
        .exec_without_returning(&txn)
        .await
        .map_err(map_db_err)?;
        let entry = cache_entry::Entity::find_by_id(sha256.to_owned())
            .lock_shared()
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .map(from_row)
            .ok_or_else(|| PersistenceError::Conflict(format!("cache entry {sha256} gone")))?;
        insert_proof(&txn, sha256, origin, at).await?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(entry)
    }

    async fn add_cache_proof(
        &self,
        sha256: &str,
        origin: &CacheOrigin,
        at: DateTime<Utc>,
    ) -> Result<bool> {
        let txn = self.begin_write_read_committed().await?;
        let exists = cache_entry::Entity::find_by_id(sha256.to_owned())
            .lock_shared()
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .is_some();
        if exists {
            insert_proof(&txn, sha256, origin, at).await?;
        }
        txn.commit().await.map_err(map_db_err)?;
        Ok(exists)
    }

    async fn record_cache_hit(
        &self,
        sha256: &str,
        storage_key: &str,
        at: DateTime<Utc>,
    ) -> Result<bool> {
        let updated = cache_entry::Entity::update_many()
            .col_expr(cache_entry::Column::LastAccessAt, Expr::value(at))
            .col_expr(
                cache_entry::Column::HitCount,
                Expr::col(cache_entry::Column::HitCount).add(1),
            )
            .filter(cache_entry::Column::Sha256.eq(sha256))
            .filter(cache_entry::Column::StorageKey.eq(storage_key))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(updated.rows_affected > 0)
    }

    async fn delete_cache_entry(&self, sha256: &str, storage_key: &str) -> Result<bool> {
        let deleted = cache_entry::Entity::delete_many()
            .filter(cache_entry::Column::Sha256.eq(sha256))
            .filter(cache_entry::Column::StorageKey.eq(storage_key))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(deleted.rows_affected > 0)
    }

    async fn evict_cache_entry(
        &self,
        sha256: &str,
        storage_key: &str,
        hit_count: u64,
    ) -> Result<bool> {
        let deleted = cache_entry::Entity::delete_many()
            .filter(cache_entry::Column::Sha256.eq(sha256))
            .filter(cache_entry::Column::StorageKey.eq(storage_key))
            .filter(cache_entry::Column::HitCount.eq(i64::try_from(hit_count).unwrap_or(i64::MAX)))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(deleted.rows_affected > 0)
    }

    async fn delete_unproven_cache_entry(&self, sha256: &str, storage_key: &str) -> Result<bool> {
        // The entry locked, then its proofs read in a statement of their own:
        // a proof committed meanwhile is seen (read committed), and one being
        // committed waits for the lock.
        let txn = self.begin_write_read_committed().await?;
        let locked = cache_entry::Entity::find_by_id(sha256.to_owned())
            .filter(cache_entry::Column::StorageKey.eq(storage_key))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(map_db_err)?;
        let proven = cache_proof::Entity::find()
            .filter(cache_proof::Column::Sha256.eq(sha256))
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .is_some();
        if locked.is_none() || proven {
            txn.commit().await.map_err(map_db_err)?;
            return Ok(false);
        }
        let deleted = cache_entry::Entity::delete_many()
            .filter(cache_entry::Column::Sha256.eq(sha256))
            .filter(cache_entry::Column::StorageKey.eq(storage_key))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(deleted.rows_affected > 0)
    }

    async fn prune_cache_proofs(&self) -> Result<u64> {
        let watched = Query::select()
            .expr(Expr::val(1))
            .from(source::Entity)
            .and_where(
                Expr::col((source::Entity, source::Column::ForgeId))
                    .equals((cache_proof::Entity, cache_proof::Column::ForgeId)),
            )
            .and_where(
                lower((source::Entity, source::Column::Owner))
                    .eq(lower((cache_proof::Entity, cache_proof::Column::Owner))),
            )
            .and_where(
                lower((source::Entity, source::Column::Repo))
                    .eq(lower((cache_proof::Entity, cache_proof::Column::Repo))),
            )
            .to_owned();
        let deleted = cache_proof::Entity::delete_many()
            .filter(Expr::not_exists(watched))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(deleted.rows_affected)
    }
}
