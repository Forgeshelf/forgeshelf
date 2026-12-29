//! `SnapshotRepository`: snapshots and their content-addressed blobs.

use std::collections::{BTreeMap, HashSet};

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shelf_core::model::{Channel, SnapshotStatus};
use shelf_core::repository::{PersistenceError, Result, SnapshotRepository};
use shelf_core::snapshot::{NewSnapshot, PruneSummary, Snapshot};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::{map_db_err, parse_enum};
use crate::entity::{blob, environment, environment_version, snapshot};

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn from_row(row: snapshot::Model) -> Result<Snapshot> {
    let bad = |what: &str| PersistenceError::Mapping(format!("snapshot manifest: {what}"));
    let m = &row.manifest;
    let files = m["files"]
        .as_object()
        .ok_or_else(|| bad("files"))?
        .iter()
        .map(|(path, sha)| {
            Ok((
                path.clone(),
                sha.as_str().ok_or_else(|| bad("sha"))?.to_owned(),
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let published_at = row.published_at.ok_or_else(|| bad("published_at"))?;
    Ok(Snapshot {
        id: row.id,
        shelf_id: row.shelf_id,
        channel: parse_enum(&row.channel)?,
        fingerprint: m["fingerprint"]
            .as_str()
            .ok_or_else(|| bad("fingerprint"))?
            .to_owned(),
        files,
        packages: m["packages"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0),
        published_at,
        signed_at: date(&m["signedAt"]).unwrap_or(published_at),
        valid_until: date(&m["validUntil"]),
    })
}

/// A date of a manifest (RFC 3339), if set.
pub(crate) fn date(value: &Value) -> Option<chrono::DateTime<Utc>> {
    value
        .as_str()
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        .map(|d| d.with_timezone(&Utc))
}

/// PostgreSQL advisory lock key: publications hold it shared while they
/// store blobs and their manifest, the pruning exclusively, so a blob a
/// publication reuses is never deleted before its manifest is committed.
pub const BLOB_LOCK: i64 = 0x666f_7267_6573_6862;

/// Take [`BLOB_LOCK`] until the transaction ends (SQLite write
/// transactions are serialized already). The transaction must read
/// committed rows, so that what it reads after the lock is current.
pub(crate) async fn lock_blobs(txn: &sea_orm::DatabaseTransaction, exclusive: bool) -> Result<()> {
    use sea_orm::ConnectionTrait;
    if txn.get_database_backend() != sea_orm::DbBackend::Postgres {
        return Ok(());
    }
    let function = if exclusive {
        "pg_advisory_xact_lock"
    } else {
        "pg_advisory_xact_lock_shared"
    };
    txn.query_one_raw(sea_orm::Statement::from_string(
        sea_orm::DbBackend::Postgres,
        format!("SELECT {function}({BLOB_LOCK})"),
    ))
    .await
    .map_err(map_db_err)?;
    Ok(())
}

/// Stores the files' contents as blobs (each once; those already stored
/// are kept) and returns the served path to blob SHA-256 map.
pub(crate) async fn store_blobs(
    txn: &sea_orm::DatabaseTransaction,
    files: Vec<(String, Vec<u8>)>,
    now: chrono::DateTime<Utc>,
) -> Result<BTreeMap<String, String>> {
    lock_blobs(txn, false).await?;
    let mut paths = BTreeMap::new();
    let mut blobs = Vec::new();
    let mut seen = HashSet::new();
    for (path, bytes) in files {
        let sha = sha256_hex(&bytes);
        if seen.insert(sha.clone()) {
            blobs.push((sha.clone(), bytes));
        }
        paths.insert(path, sha);
    }
    let known: HashSet<String> = blob::Entity::find()
        .select_only()
        .column(blob::Column::Sha256)
        .filter(blob::Column::Sha256.is_in(blobs.iter().map(|(s, _)| s.clone())))
        .into_tuple::<String>()
        .all(txn)
        .await
        .map_err(map_db_err)?
        .into_iter()
        .collect();
    for (sha, bytes) in blobs.into_iter().filter(|(s, _)| !known.contains(s)) {
        blob::Entity::insert(blob::ActiveModel {
            sha256: Set(sha),
            size: Set(i64::try_from(bytes.len()).unwrap_or(i64::MAX)),
            data: Set(bytes),
            created_at: Set(now),
        })
        // A concurrent publication may have stored it meanwhile.
        .on_conflict_do_nothing_on([blob::Column::Sha256])
        .exec(txn)
        .await
        .map_err(map_db_err)?;
    }
    Ok(paths)
}

#[async_trait]
impl SnapshotRepository for SeaOrmRepository {
    async fn current_snapshot(&self, shelf_id: Uuid, channel: Channel) -> Result<Option<Snapshot>> {
        snapshot::Entity::find()
            .filter(snapshot::Column::ShelfId.eq(shelf_id))
            .filter(snapshot::Column::Channel.eq(channel.as_str()))
            .filter(snapshot::Column::Status.eq(SnapshotStatus::Ready.as_str()))
            .filter(snapshot::Column::PublishedAt.is_not_null())
            .order_by_desc(snapshot::Column::PublishedAt)
            .order_by_desc(snapshot::Column::Id)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row)
            .transpose()
    }

    async fn publish_snapshot(&self, new: NewSnapshot) -> Result<Snapshot> {
        let now = Utc::now();
        let txn = self.begin_write_read_committed().await?;
        let files = store_blobs(&txn, new.files, now).await?;
        let manifest: Value = json!({
            "fingerprint": new.fingerprint,
            "packages": new.packages,
            "files": files,
            "signedAt": now.to_rfc3339(),
            "validUntil": new.valid_until.map(|v| v.to_rfc3339()),
        });
        let row = snapshot::ActiveModel {
            id: Set(Uuid::now_v7()),
            shelf_id: Set(new.shelf_id),
            channel: Set(new.channel.as_str().to_owned()),
            status: Set(SnapshotStatus::Ready.as_str().to_owned()),
            manifest: Set(manifest),
            created_at: Set(now),
            published_at: Set(Some(now)),
        };
        let row = sea_orm::ActiveModelTrait::insert(row, &txn)
            .await
            .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        from_row(row)
    }

    async fn resign_snapshot(
        &self,
        snapshot_id: Uuid,
        files: Vec<(String, Vec<u8>)>,
        signed_at: chrono::DateTime<Utc>,
        valid_until: Option<chrono::DateTime<Utc>>,
    ) -> Result<()> {
        let txn = self.begin_write_read_committed().await?;
        let files = store_blobs(&txn, files, Utc::now()).await?;
        let row = snapshot::Entity::find_by_id(snapshot_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let mut manifest = row.manifest.clone();
        manifest["files"] = json!(files);
        manifest["signedAt"] = json!(signed_at.to_rfc3339());
        manifest["validUntil"] = json!(valid_until.map(|v| v.to_rfc3339()));
        let mut row: snapshot::ActiveModel = row.into();
        row.manifest = Set(manifest);
        sea_orm::ActiveModelTrait::update(row, &txn)
            .await
            .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)
    }

    async fn recently_published(
        &self,
        shelf_id: Uuid,
        channel: Channel,
        sha256: &str,
        recent: u64,
    ) -> Result<bool> {
        let manifests: Vec<Value> = snapshot::Entity::find()
            .select_only()
            .column(snapshot::Column::Manifest)
            .filter(snapshot::Column::ShelfId.eq(shelf_id))
            .filter(snapshot::Column::Channel.eq(channel.as_str()))
            .filter(snapshot::Column::PublishedAt.is_not_null())
            .order_by_desc(snapshot::Column::PublishedAt)
            .limit(recent)
            .into_tuple::<Value>()
            .all(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(manifests.iter().any(|m| {
            m["files"]
                .as_object()
                .is_some_and(|files| files.values().any(|v| v.as_str() == Some(sha256)))
        }))
    }

    async fn prune_snapshots(&self, keep: u64) -> Result<PruneSummary> {
        let txn = self.begin_write_read_committed().await?;
        lock_blobs(&txn, true).await?;
        let rows: Vec<(Uuid, Uuid, String)> = snapshot::Entity::find()
            .select_only()
            .column(snapshot::Column::Id)
            .column(snapshot::Column::ShelfId)
            .column(snapshot::Column::Channel)
            .filter(snapshot::Column::PublishedAt.is_not_null())
            .order_by_asc(snapshot::Column::ShelfId)
            .order_by_asc(snapshot::Column::Channel)
            .order_by_desc(snapshot::Column::PublishedAt)
            .order_by_desc(snapshot::Column::Id)
            .into_tuple()
            .all(&txn)
            .await
            .map_err(map_db_err)?;
        // Rows come newest first within each shelf channel.
        let mut seen: BTreeMap<(Uuid, String), u64> = BTreeMap::new();
        let old: Vec<Uuid> = rows
            .into_iter()
            .filter_map(|(id, shelf, channel)| {
                let n = seen.entry((shelf, channel)).or_default();
                *n += 1;
                (*n > keep).then_some(id)
            })
            .collect();
        let mut summary = PruneSummary::default();
        for ids in old.chunks(500) {
            summary.snapshots += snapshot::Entity::delete_many()
                .filter(snapshot::Column::Id.is_in(ids.iter().copied()))
                .exec(&txn)
                .await
                .map_err(map_db_err)?
                .rows_affected;
        }

        // Environment versions beyond the same window go too.
        let versions: Vec<(Uuid, Uuid)> = environment_version::Entity::find()
            .select_only()
            .column(environment_version::Column::Id)
            .column(environment_version::Column::EnvironmentId)
            .order_by_asc(environment_version::Column::EnvironmentId)
            .order_by_desc(environment_version::Column::PromotedAt)
            .order_by_desc(environment_version::Column::Id)
            .into_tuple()
            .all(&txn)
            .await
            .map_err(map_db_err)?;
        let mut per_env: BTreeMap<Uuid, u64> = BTreeMap::new();
        let old_versions: Vec<Uuid> = versions
            .into_iter()
            .filter_map(|(id, env)| {
                let n = per_env.entry(env).or_default();
                *n += 1;
                (*n > keep).then_some(id)
            })
            .collect();
        for ids in old_versions.chunks(500) {
            environment_version::Entity::delete_many()
                .filter(environment_version::Column::Id.is_in(ids.iter().copied()))
                .exec(&txn)
                .await
                .map_err(map_db_err)?;
        }

        let mut manifests: Vec<Value> = snapshot::Entity::find()
            .select_only()
            .column(snapshot::Column::Manifest)
            .into_tuple()
            .all(&txn)
            .await
            .map_err(map_db_err)?;
        // Blobs of environment versions are kept as well.
        manifests.extend(
            environment_version::Entity::find()
                .select_only()
                .column(environment_version::Column::Manifest)
                .into_tuple::<Value>()
                .all(&txn)
                .await
                .map_err(map_db_err)?,
        );
        let listed: HashSet<&str> = manifests
            .iter()
            .filter_map(|m| m["files"].as_object())
            .flat_map(|files| files.values().filter_map(Value::as_str))
            .collect();
        let stored: Vec<String> = blob::Entity::find()
            .select_only()
            .column(blob::Column::Sha256)
            .into_tuple()
            .all(&txn)
            .await
            .map_err(map_db_err)?;
        let orphans: Vec<&String> = stored
            .iter()
            .filter(|sha| !listed.contains(sha.as_str()))
            .collect();
        for shas in orphans.chunks(500) {
            summary.blobs += blob::Entity::delete_many()
                .filter(blob::Column::Sha256.is_in(shas.iter().map(|s| (*s).clone())))
                .exec(&txn)
                .await
                .map_err(map_db_err)?
                .rows_affected;
        }
        txn.commit().await.map_err(map_db_err)?;
        Ok(summary)
    }

    async fn listed_files(
        &self,
        shelf: Option<Uuid>,
        suffixes: &[&str],
    ) -> Result<Vec<(String, String)>> {
        let db = self.connection();
        let mut snapshots = snapshot::Entity::find()
            .select_only()
            .column(snapshot::Column::Manifest);
        let mut versions = environment_version::Entity::find()
            .select_only()
            .column(environment_version::Column::Manifest);
        if let Some(shelf) = shelf {
            snapshots = snapshots.filter(snapshot::Column::ShelfId.eq(shelf));
            let environments: Vec<Uuid> = environment::Entity::find()
                .select_only()
                .column(environment::Column::Id)
                .filter(environment::Column::ShelfId.eq(shelf))
                .into_tuple()
                .all(db)
                .await
                .map_err(map_db_err)?;
            versions =
                versions.filter(environment_version::Column::EnvironmentId.is_in(environments));
        }
        let mut manifests: Vec<Value> = snapshots.into_tuple().all(db).await.map_err(map_db_err)?;
        manifests.extend(
            versions
                .into_tuple::<Value>()
                .all(db)
                .await
                .map_err(map_db_err)?,
        );
        let mut seen = HashSet::new();
        Ok(manifests
            .iter()
            .filter_map(|m| m["files"].as_object())
            .flat_map(|files| files.iter())
            .filter(|(path, _)| suffixes.iter().any(|s| path.ends_with(s)))
            .filter_map(|(path, sha)| Some((path.clone(), sha.as_str()?.to_owned())))
            .filter(|(_, sha)| seen.insert(sha.clone()))
            .collect())
    }

    async fn blob(&self, sha256: &str) -> Result<Option<Vec<u8>>> {
        Ok(blob::Entity::find_by_id(sha256.to_owned())
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(|b| b.data))
    }
}
