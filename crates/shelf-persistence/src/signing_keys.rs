//! `SigningKeyRepository`.

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use shelf_core::repository::{Result, SigningKeyRepository};
use shelf_core::signing::{NewSigningKey, SigningKey};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::map_db_err;
use crate::entity::signing_key;

fn from_row(row: signing_key::Model) -> SigningKey {
    SigningKey {
        id: row.id,
        fingerprint: row.fingerprint,
        algorithm: row.algorithm,
        public_key: row.public_key,
        secret_key: row.secret_key,
        created_at: row.created_at,
    }
}

const OPENPGP: &str = "openpgp";
const JAR: &str = "jar";

impl SeaOrmRepository {
    async fn instance_key(&self, kind: &str) -> Result<Option<SigningKey>> {
        Ok(signing_key::Entity::find()
            .filter(signing_key::Column::ShelfId.is_null())
            .filter(signing_key::Column::Kind.eq(kind))
            .order_by_desc(signing_key::Column::CreatedAt)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row))
    }

    async fn save_instance_key(&self, kind: &str, key: NewSigningKey) -> Result<SigningKey> {
        let txn = self.begin_write().await?;
        signing_key::Entity::delete_many()
            .filter(signing_key::Column::ShelfId.is_null())
            .filter(signing_key::Column::Kind.eq(kind))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let row = signing_key::ActiveModel {
            id: Set(Uuid::now_v7()),
            shelf_id: Set(None),
            kind: Set(kind.to_owned()),
            fingerprint: Set(key.fingerprint),
            algorithm: Set(key.algorithm),
            public_key: Set(key.public_key),
            secret_key: Set(key.secret_key),
            created_at: Set(key.created_at.unwrap_or_else(Utc::now)),
        }
        .insert(&txn)
        .await
        .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(from_row(row))
    }
}

#[async_trait]
impl SigningKeyRepository for SeaOrmRepository {
    async fn instance_signing_key(&self) -> Result<Option<SigningKey>> {
        self.instance_key(OPENPGP).await
    }

    async fn save_instance_signing_key(&self, key: NewSigningKey) -> Result<SigningKey> {
        self.save_instance_key(OPENPGP, key).await
    }

    async fn instance_jar_signing_key(&self) -> Result<Option<SigningKey>> {
        self.instance_key(JAR).await
    }

    async fn save_instance_jar_signing_key(&self, key: NewSigningKey) -> Result<SigningKey> {
        self.save_instance_key(JAR, key).await
    }

    async fn shelf_signing_key(&self, shelf_id: Uuid) -> Result<Option<SigningKey>> {
        Ok(signing_key::Entity::find()
            .filter(signing_key::Column::ShelfId.eq(shelf_id))
            .order_by_desc(signing_key::Column::CreatedAt)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row))
    }

    async fn save_shelf_signing_key(
        &self,
        shelf_id: Uuid,
        kind: &str,
        key: NewSigningKey,
    ) -> Result<SigningKey> {
        let txn = self.begin_write().await?;
        signing_key::Entity::delete_many()
            .filter(signing_key::Column::ShelfId.eq(shelf_id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let row = signing_key::ActiveModel {
            id: Set(Uuid::now_v7()),
            shelf_id: Set(Some(shelf_id)),
            kind: Set(kind.to_owned()),
            fingerprint: Set(key.fingerprint),
            algorithm: Set(key.algorithm),
            public_key: Set(key.public_key),
            secret_key: Set(key.secret_key),
            created_at: Set(key.created_at.unwrap_or_else(Utc::now)),
        }
        .insert(&txn)
        .await
        .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(from_row(row))
    }

    async fn delete_shelf_signing_key(&self, shelf_id: Uuid) -> Result<()> {
        let done = signing_key::Entity::delete_many()
            .filter(signing_key::Column::ShelfId.eq(shelf_id))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        if done.rows_affected == 0 {
            return Err(shelf_core::repository::PersistenceError::NotFound);
        }
        Ok(())
    }
}
