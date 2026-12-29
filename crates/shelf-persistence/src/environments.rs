//! `EnvironmentRepository`: environments and their promotions.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde_json::{Value, json};
use shelf_core::environment::{
    Environment, EnvironmentVersion, NewEnvironmentVersion, VersionSource,
};
use shelf_core::model::Channel;
use shelf_core::repository::{EnvironmentRepository, PersistenceError, Result};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::{map_db_err, parse_enum};
use crate::entity::{environment, environment_version};
use crate::snapshots::{date, store_blobs};

fn env_from_row(row: environment::Model) -> Result<Environment> {
    Ok(Environment {
        id: row.id,
        shelf_id: row.shelf_id,
        name: row.name,
        channel: parse_enum(&row.channel)?,
        created_at: row.created_at,
    })
}

fn version_from_row(row: environment_version::Model) -> Result<EnvironmentVersion> {
    let bad = |what: &str| PersistenceError::Mapping(format!("environment version: {what}"));
    let m = &row.manifest;
    let source = if let Some(s) = m.get("snapshot") {
        VersionSource::Snapshot {
            id: s["id"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| bad("snapshot id"))?,
            published_at: s["publishedAt"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| bad("snapshot date"))?,
        }
    } else {
        VersionSource::Rollback {
            version_id: m["rollback"]["versionId"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| bad("source"))?,
        }
    };
    let files = m["files"]
        .as_object()
        .ok_or_else(|| bad("files"))?
        .iter()
        .map(|(p, sha)| {
            Ok((
                p.clone(),
                sha.as_str().ok_or_else(|| bad("sha"))?.to_owned(),
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    Ok(EnvironmentVersion {
        id: row.id,
        environment_id: row.environment_id,
        source,
        packages: m["packages"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0),
        files,
        promoted_at: row.promoted_at,
        promoted_by: row.promoted_by,
        signed_at: date(&m["signedAt"]).unwrap_or(row.promoted_at),
        valid_until: date(&m["validUntil"]),
    })
}

#[async_trait]
impl EnvironmentRepository for SeaOrmRepository {
    async fn list_environments(&self, shelf_id: Uuid) -> Result<Vec<Environment>> {
        environment::Entity::find()
            .filter(environment::Column::ShelfId.eq(shelf_id))
            .order_by_asc(environment::Column::Name)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(env_from_row)
            .collect()
    }

    async fn find_environment(&self, id: Uuid) -> Result<Option<Environment>> {
        environment::Entity::find_by_id(id)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(env_from_row)
            .transpose()
    }

    async fn find_environment_by_name(
        &self,
        shelf_id: Uuid,
        name: &str,
    ) -> Result<Option<Environment>> {
        environment::Entity::find()
            .filter(environment::Column::ShelfId.eq(shelf_id))
            .filter(environment::Column::Name.eq(name))
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(env_from_row)
            .transpose()
    }

    async fn create_environment(
        &self,
        shelf_id: Uuid,
        name: &str,
        channel: Channel,
    ) -> Result<Environment> {
        let row = environment::ActiveModel {
            id: Set(Uuid::now_v7()),
            shelf_id: Set(shelf_id),
            name: Set(name.to_owned()),
            channel: Set(channel.as_str().to_owned()),
            created_at: Set(Utc::now()),
        }
        .insert(self.connection())
        .await
        .map_err(map_db_err)?;
        env_from_row(row)
    }

    async fn delete_environment(&self, id: Uuid) -> Result<()> {
        let txn = self.begin_write().await?;
        environment_version::Entity::delete_many()
            .filter(environment_version::Column::EnvironmentId.eq(id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let done = environment::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        if done.rows_affected == 0 {
            return Err(PersistenceError::NotFound);
        }
        txn.commit().await.map_err(map_db_err)
    }

    async fn promote_environment(&self, new: NewEnvironmentVersion) -> Result<EnvironmentVersion> {
        let now = Utc::now();
        let txn = self.begin_write_read_committed().await?;
        let files = store_blobs(&txn, new.files, now).await?;
        let source: Value = match new.source {
            VersionSource::Snapshot { id, published_at } => {
                json!({ "snapshot": { "id": id, "publishedAt": published_at.to_rfc3339() } })
            }
            VersionSource::Rollback { version_id } => {
                json!({ "rollback": { "versionId": version_id } })
            }
        };
        let mut manifest = source;
        manifest["packages"] = new.packages.into();
        manifest["files"] = json!(files);
        manifest["signedAt"] = json!(now.to_rfc3339());
        manifest["validUntil"] = json!(new.valid_until.map(|v| v.to_rfc3339()));
        let row = environment_version::ActiveModel {
            id: Set(Uuid::now_v7()),
            environment_id: Set(new.environment_id),
            manifest: Set(manifest),
            promoted_at: Set(now),
            promoted_by: Set(new.promoted_by),
        }
        .insert(&txn)
        .await
        .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        version_from_row(row)
    }

    async fn resign_environment_version(
        &self,
        version_id: Uuid,
        files: Vec<(String, Vec<u8>)>,
        signed_at: chrono::DateTime<Utc>,
        valid_until: Option<chrono::DateTime<Utc>>,
    ) -> Result<()> {
        let txn = self.begin_write_read_committed().await?;
        let files = store_blobs(&txn, files, Utc::now()).await?;
        let row = environment_version::Entity::find_by_id(version_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let mut manifest = row.manifest.clone();
        manifest["files"] = json!(files);
        manifest["signedAt"] = json!(signed_at.to_rfc3339());
        manifest["validUntil"] = json!(valid_until.map(|v| v.to_rfc3339()));
        let mut row: environment_version::ActiveModel = row.into();
        row.manifest = Set(manifest);
        row.update(&txn).await.map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)
    }

    async fn environment_versions(
        &self,
        environment_id: Uuid,
        limit: u64,
    ) -> Result<Vec<EnvironmentVersion>> {
        environment_version::Entity::find()
            .filter(environment_version::Column::EnvironmentId.eq(environment_id))
            .order_by_desc(environment_version::Column::PromotedAt)
            .order_by_desc(environment_version::Column::Id)
            .limit(limit)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(version_from_row)
            .collect()
    }

    async fn environment_recently_listed(
        &self,
        environment_id: Uuid,
        sha256: &str,
        recent: u64,
    ) -> Result<bool> {
        let manifests: Vec<Value> = environment_version::Entity::find()
            .select_only()
            .column(environment_version::Column::Manifest)
            .filter(environment_version::Column::EnvironmentId.eq(environment_id))
            .order_by_desc(environment_version::Column::PromotedAt)
            .limit(recent)
            .into_tuple()
            .all(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(manifests.iter().any(|m| {
            m["files"]
                .as_object()
                .is_some_and(|files| files.values().any(|v| v.as_str() == Some(sha256)))
        }))
    }
}
