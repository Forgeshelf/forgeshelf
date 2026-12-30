//! `PackageMetaRepository`: parsed headers and indexing failures.

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::{Expr, ExprTrait, OnConflict, Query};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect,
};
use shelf_core::model::PackageFormat;
use shelf_core::package::{
    IndexJob, IndexState, MAX_INDEX_ATTEMPTS, MetaKey, PackageSummary, ParsedMeta, ParserVersions,
    retry_delay,
};
use shelf_core::repository::{PackageMetaRepository, PersistenceError, Result};

use crate::SeaOrmRepository;
use crate::db::{map_db_err, parse_enum};
use crate::entity::{asset, package_meta, release, source};

const INDEXED: &str = "indexed";
const FAILED: &str = "failed";
/// Values per `IN (...)` list, well below every backend's limit.
const CHUNK: usize = 500;

fn version_i32(version: u32) -> i32 {
    i32::try_from(version).unwrap_or(i32::MAX)
}

/// What listings need from a row: everything but the parsed header itself
/// (`data`, up to megabytes per RPM).
#[derive(Debug, FromQueryResult)]
struct StateRow {
    format: String,
    parser_version: i32,
    sha256: String,
    scope: String,
    status: String,
    package_name: Option<String>,
    package_version: Option<String>,
    package_arch: Option<String>,
    error: Option<String>,
    retry_at: Option<DateTime<Utc>>,
}

type RowKey = (String, i32, String, String);

/// Stored states for these SHA-256s, by key (`ix_package_meta_sha256`).
async fn rows_for(
    repo: &SeaOrmRepository,
    shas: impl IntoIterator<Item = String>,
) -> Result<HashMap<RowKey, StateRow>> {
    let shas: Vec<String> = shas
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut rows = HashMap::new();
    for chunk in shas.chunks(CHUNK) {
        for row in package_meta::Entity::find()
            .select_only()
            .columns([
                package_meta::Column::Format,
                package_meta::Column::ParserVersion,
                package_meta::Column::Sha256,
                package_meta::Column::Scope,
                package_meta::Column::Status,
                package_meta::Column::PackageName,
                package_meta::Column::PackageVersion,
                package_meta::Column::PackageArch,
                package_meta::Column::Error,
                package_meta::Column::RetryAt,
            ])
            .filter(package_meta::Column::Sha256.is_in(chunk.iter().cloned()))
            .into_model::<StateRow>()
            .all(repo.connection())
            .await
            .map_err(map_db_err)?
        {
            rows.insert(
                (
                    row.format.clone(),
                    row.parser_version,
                    row.sha256.clone(),
                    row.scope.clone(),
                ),
                row,
            );
        }
    }
    Ok(rows)
}

fn row_key(key: &MetaKey) -> RowKey {
    (
        key.format.as_str().to_owned(),
        version_i32(key.parser_version),
        key.sha256.clone(),
        key.scope.to_string(),
    )
}

fn upsert() -> OnConflict {
    OnConflict::columns([
        package_meta::Column::Format,
        package_meta::Column::ParserVersion,
        package_meta::Column::Sha256,
        package_meta::Column::Scope,
    ])
    .update_columns([
        package_meta::Column::Status,
        package_meta::Column::PackageName,
        package_meta::Column::PackageVersion,
        package_meta::Column::PackageArch,
        package_meta::Column::Data,
        package_meta::Column::Error,
        package_meta::Column::Attempts,
        package_meta::Column::RetryAt,
        package_meta::Column::UpdatedAt,
    ])
    .to_owned()
}

async fn insert_meta<C: sea_orm::ConnectionTrait>(
    conn: &C,
    key: &MetaKey,
    meta: ParsedMeta,
) -> Result<()> {
    let data: serde_json::Value = serde_json::from_str(&meta.data)
        .map_err(|e| PersistenceError::Mapping(format!("package meta: {e}")))?;
    let (format, parser_version, sha256, scope) = row_key(key);
    package_meta::Entity::insert(package_meta::ActiveModel {
        format: Set(format),
        parser_version: Set(parser_version),
        sha256: Set(sha256),
        scope: Set(scope),
        status: Set(INDEXED.to_owned()),
        package_name: Set(Some(meta.summary.name)),
        package_version: Set(Some(meta.summary.version)),
        package_arch: Set(Some(meta.summary.arch)),
        data: Set(Some(data)),
        error: Set(None),
        attempts: Set(0),
        retry_at: Set(None),
        updated_at: Set(Utc::now()),
    })
    .on_conflict(upsert())
    .exec(conn)
    .await
    .map_err(map_db_err)?;
    Ok(())
}

#[async_trait]
impl PackageMetaRepository for SeaOrmRepository {
    async fn pending_index_jobs(
        &self,
        versions: &ParserVersions,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<IndexJob>> {
        let formats: Vec<&str> = versions.0.iter().map(|(f, _)| f.as_str()).collect();
        if formats.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let sources: HashMap<_, _> = source::Entity::find()
            .filter(source::Column::Enabled.eq(true))
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|s| (s.id, s))
            .collect();
        let source_ids: Vec<_> = sources.keys().copied().collect();
        let mut owners = HashMap::new();
        for chunk in source_ids.chunks(CHUNK) {
            owners.extend(
                release::Entity::find()
                    .filter(release::Column::SourceId.is_in(chunk.iter().copied()))
                    .filter(release::Column::RemovedAt.is_null())
                    .all(self.connection())
                    .await
                    .map_err(map_db_err)?
                    .into_iter()
                    .map(|r| (r.id, r.source_id)),
            );
        }
        let releases: Vec<_> = owners.keys().copied().collect();
        let mut assets = Vec::new();
        for chunk in releases.chunks(CHUNK) {
            assets.extend(
                asset::Entity::find()
                    .filter(asset::Column::ReleaseId.is_in(chunk.iter().copied()))
                    .filter(asset::Column::Format.is_in(formats.iter().copied()))
                    .filter(asset::Column::Sha256.is_not_null())
                    .order_by_desc(asset::Column::CreatedAt)
                    .all(self.connection())
                    .await
                    .map_err(map_db_err)?,
            );
        }
        // Newest assets first, across chunks.
        assets.sort_by_key(|a| std::cmp::Reverse(a.created_at));

        let rows = rows_for(self, assets.iter().filter_map(|a| a.sha256.clone())).await?;
        let mut seen = HashSet::new();
        let mut jobs = Vec::new();
        for a in assets {
            let (Some(format), Some(sha256)) = (a.format.as_deref(), a.sha256) else {
                continue;
            };
            let Some(source) = owners.get(&a.release_id).and_then(|id| sources.get(id)) else {
                continue;
            };
            let format: PackageFormat = parse_enum(format)?;
            let Some(key) = versions.key(format, &sha256, source.id) else {
                continue;
            };
            if !seen.insert(key.clone()) {
                continue;
            }
            let due = match rows.get(&row_key(&key)) {
                None => true,
                Some(row) if row.status == FAILED => row.retry_at.is_some_and(|t| t <= now),
                Some(_) => false,
            };
            if due {
                jobs.push(IndexJob {
                    key,
                    download_url: a.download_url,
                    size: u64::try_from(a.size).unwrap_or(0),
                    forge_id: source.forge_id,
                    owner: source.owner.clone(),
                    repo: source.repo.clone(),
                });
                if jobs.len() as u64 >= limit {
                    break;
                }
            }
        }
        Ok(jobs)
    }

    async fn store_package_meta(&self, key: &MetaKey, meta: ParsedMeta) -> Result<()> {
        insert_meta(self.connection(), key, meta).await
    }

    async fn store_indexed_meta(&self, job: &IndexJob, meta: ParsedMeta) -> Result<bool> {
        let txn = self.begin_write().await?;
        let watching = source::Entity::find_by_id(job.key.scope)
            .filter(crate::repository::watching_repo(
                job.forge_id,
                &job.owner,
                &job.repo,
            ))
            .lock(sea_orm::sea_query::LockType::NoKeyUpdate)
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .is_some();
        if !watching {
            return Ok(false);
        }
        insert_meta(&txn, &job.key, meta).await?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(true)
    }

    async fn record_index_failure(
        &self,
        key: &MetaKey,
        error: &str,
        transient: bool,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let (format, version, sha, scope) = row_key(key);
        let previous =
            package_meta::Entity::find_by_id((format.clone(), version, sha.clone(), scope.clone()))
                .one(self.connection())
                .await
                .map_err(map_db_err)?
                .filter(|row| row.status == FAILED)
                .map_or(0, |row| row.attempts);
        let attempts = previous.saturating_add(1);
        let attempts_u32 = u32::try_from(attempts).unwrap_or(u32::MAX);
        let retry_at = (transient && attempts_u32 < MAX_INDEX_ATTEMPTS)
            .then(|| now + retry_delay(attempts_u32));
        package_meta::Entity::insert(package_meta::ActiveModel {
            format: Set(format),
            parser_version: Set(version),
            sha256: Set(sha),
            scope: Set(scope),
            status: Set(FAILED.to_owned()),
            package_name: Set(None),
            package_version: Set(None),
            package_arch: Set(None),
            data: Set(None),
            error: Set(Some(error.to_owned())),
            attempts: Set(attempts),
            retry_at: Set(retry_at),
            updated_at: Set(now),
        })
        .on_conflict(upsert())
        .exec(self.connection())
        .await
        .map_err(map_db_err)?;
        Ok(())
    }

    async fn package_meta(&self, key: &MetaKey) -> Result<Option<String>> {
        Ok(package_meta::Entity::find_by_id(row_key(key))
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .filter(|row| row.status == INDEXED)
            .and_then(|row| row.data)
            .map(|data| data.to_string()))
    }

    async fn index_states(&self, keys: &[MetaKey]) -> Result<Vec<IndexState>> {
        let rows = rows_for(self, keys.iter().map(|k| k.sha256.clone())).await?;
        keys.iter()
            .map(|key| {
                let Some(row) = rows.get(&row_key(key)) else {
                    return Ok(IndexState::Pending);
                };
                match row.status.as_str() {
                    INDEXED => Ok(IndexState::Indexed(PackageSummary {
                        name: row.package_name.clone().unwrap_or_default(),
                        version: row.package_version.clone().unwrap_or_default(),
                        arch: row.package_arch.clone().unwrap_or_default(),
                    })),
                    FAILED => Ok(IndexState::Failed {
                        error: row.error.clone().unwrap_or_default(),
                        retry_at: row.retry_at,
                    }),
                    other => Err(PersistenceError::Mapping(format!(
                        "unknown package_meta status {other:?}"
                    ))),
                }
            })
            .collect()
    }

    async fn prune_package_meta(
        &self,
        versions: &ParserVersions,
        before: DateTime<Utc>,
    ) -> Result<u64> {
        let used = Query::select()
            .expr(Expr::val(1))
            .from(asset::Entity)
            .and_where(
                Expr::col((asset::Entity, asset::Column::Sha256))
                    .equals((package_meta::Entity, package_meta::Column::Sha256)),
            )
            .to_owned();
        let mut unneeded = Condition::any().add(Expr::not_exists(used));
        if !versions.0.is_empty() {
            let current = versions
                .0
                .iter()
                .fold(Condition::any(), |any, (format, version)| {
                    any.add(
                        Condition::all()
                            .add(package_meta::Column::Format.eq(format.as_str()))
                            .add(package_meta::Column::ParserVersion.eq(version_i32(*version))),
                    )
                });
            unneeded = unneeded.add(current.not());
        }
        Ok(package_meta::Entity::delete_many()
            .filter(package_meta::Column::UpdatedAt.lt(before))
            .filter(unneeded)
            .exec(self.connection())
            .await
            .map_err(map_db_err)?
            .rows_affected)
    }
}
