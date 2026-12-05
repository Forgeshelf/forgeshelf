//! `SigningKeyRepository`.

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, TransactionTrait,
};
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

#[async_trait]
impl SigningKeyRepository for SeaOrmRepository {
    async fn instance_signing_key(&self) -> Result<Option<SigningKey>> {
        Ok(signing_key::Entity::find()
            .filter(signing_key::Column::ShelfId.is_null())
            .order_by_desc(signing_key::Column::CreatedAt)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row))
    }

    async fn save_instance_signing_key(&self, key: NewSigningKey) -> Result<SigningKey> {
        let txn = self.connection().begin().await.map_err(map_db_err)?;
        signing_key::Entity::delete_many()
            .filter(signing_key::Column::ShelfId.is_null())
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let row = signing_key::ActiveModel {
            id: Set(Uuid::now_v7()),
            shelf_id: Set(None),
            fingerprint: Set(key.fingerprint),
            algorithm: Set(key.algorithm),
            public_key: Set(key.public_key),
            secret_key: Set(key.secret_key),
            created_at: Set(Utc::now()),
        }
        .insert(&txn)
        .await
        .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(from_row(row))
    }
}
