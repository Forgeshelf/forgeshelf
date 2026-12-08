//! `ReadTokenRepository`: tokens and their read grants.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
};
use shelf_core::access::{Object, Subject};
use shelf_core::model::GrantLevel;
use shelf_core::repository::{PersistenceError, ReadTokenRepository, Result};
use shelf_core::token::{NewReadToken, ReadToken};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::map_db_err;
use crate::entity::{grant, read_token};

fn from_row(row: read_token::Model) -> ReadToken {
    ReadToken {
        id: row.id,
        name: row.name,
        created_by: row.created_by,
        created_at: row.created_at,
        last_used_at: row.last_used_at,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
    }
}

#[async_trait]
impl ReadTokenRepository for SeaOrmRepository {
    async fn create_read_token(&self, new: NewReadToken) -> Result<ReadToken> {
        let now = Utc::now();
        let id = Uuid::now_v7();
        let txn = self.begin_write().await?;
        let row = read_token::ActiveModel {
            id: Set(id),
            name: Set(new.name),
            token_hash: Set(new.token_hash),
            created_by: Set(new.created_by),
            created_at: Set(now),
            last_used_at: Set(None),
            expires_at: Set(new.expires_at),
            revoked_at: Set(None),
        }
        .insert(&txn)
        .await
        .map_err(map_db_err)?;
        let subject = Subject::Token(id);
        let objects: Vec<Object> = if new.shelf_ids.is_empty() {
            vec![Object::Instance]
        } else {
            let mut seen = std::collections::HashSet::new();
            new.shelf_ids
                .iter()
                .filter(|s| seen.insert(**s))
                .map(|s| Object::Shelf(*s))
                .collect()
        };
        for object in objects {
            grant::ActiveModel {
                id: Set(Uuid::now_v7()),
                subject_kind: Set(subject.kind().as_str().into()),
                subject_id: Set(subject.id()),
                object_kind: Set(object.kind().as_str().into()),
                object_id: Set(object.id()),
                level: Set(GrantLevel::Read.as_str().into()),
                created_by: Set(Some(new.created_by)),
                origin: sea_orm::ActiveValue::Set("local".into()),
                created_at: Set(now),
            }
            .insert(&txn)
            .await
            .map_err(map_db_err)?;
        }
        txn.commit().await.map_err(map_db_err)?;
        Ok(from_row(row))
    }

    async fn list_read_tokens(&self) -> Result<Vec<ReadToken>> {
        Ok(read_token::Entity::find()
            .order_by_desc(read_token::Column::CreatedAt)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(from_row)
            .collect())
    }

    async fn revoke_read_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<ReadToken> {
        let txn = self.begin_write().await?;
        let row = read_token::Entity::find_by_id(id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let row = if row.revoked_at.is_none() {
            let mut active = row.into_active_model();
            active.revoked_at = Set(Some(at));
            active.update(&txn).await.map_err(map_db_err)?
        } else {
            row
        };
        grant::Entity::delete_many()
            .filter(grant::Column::SubjectKind.eq(Subject::Token(id).kind().as_str()))
            .filter(grant::Column::SubjectId.eq(id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(from_row(row))
    }

    async fn find_read_token_by_hash(&self, token_hash: &str) -> Result<Option<ReadToken>> {
        Ok(read_token::Entity::find()
            .filter(read_token::Column::TokenHash.eq(token_hash))
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row))
    }

    async fn read_token_shelves(&self) -> Result<std::collections::HashMap<Uuid, Vec<Uuid>>> {
        let mut out: std::collections::HashMap<Uuid, Vec<Uuid>> = std::collections::HashMap::new();
        for row in grant::Entity::find()
            .filter(grant::Column::SubjectKind.eq(Subject::Token(Uuid::nil()).kind().as_str()))
            .filter(grant::Column::ObjectKind.eq(Object::Shelf(Uuid::nil()).kind().as_str()))
            .all(self.connection())
            .await
            .map_err(map_db_err)?
        {
            out.entry(row.subject_id).or_default().push(row.object_id);
        }
        Ok(out)
    }

    async fn touch_read_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<()> {
        read_token::Entity::update_many()
            .col_expr(read_token::Column::LastUsedAt, at.into())
            .filter(read_token::Column::Id.eq(id))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(())
    }
}
