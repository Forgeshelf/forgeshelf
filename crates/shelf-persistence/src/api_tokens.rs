//! `ApiTokenRepository`: API tokens and their scopes.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter,
    QueryOrder,
};
use shelf_core::access::Object;
use shelf_core::api_token::{ApiScope, ApiToken, NewApiToken};
use shelf_core::repository::{ApiTokenRepository, PersistenceError, Result};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::{map_db_err, parse_enum};
use crate::entity::{api_token, api_token_scope};

fn scope_from_row(row: &api_token_scope::Model) -> Result<ApiScope> {
    Ok(ApiScope {
        object: Object::from_parts(parse_enum(&row.object_kind)?, row.object_id),
        level: parse_enum(&row.level)?,
    })
}

fn from_row(row: api_token::Model, scopes: Vec<ApiScope>) -> ApiToken {
    ApiToken {
        id: row.id,
        name: row.name,
        created_by: row.created_by,
        scopes,
        created_at: row.created_at,
        last_used_at: row.last_used_at,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
    }
}

/// `rows` with their scopes, in one query.
async fn with_scopes<C: ConnectionTrait>(
    db: &C,
    rows: Vec<api_token::Model>,
) -> Result<Vec<ApiToken>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut scopes: HashMap<Uuid, Vec<ApiScope>> = HashMap::new();
    for row in api_token_scope::Entity::find()
        .filter(api_token_scope::Column::ApiTokenId.is_in(rows.iter().map(|r| r.id)))
        .all(db)
        .await
        .map_err(map_db_err)?
    {
        scopes
            .entry(row.api_token_id)
            .or_default()
            .push(scope_from_row(&row)?);
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            let s = scopes.remove(&row.id).unwrap_or_default();
            from_row(row, s)
        })
        .collect())
}

async fn one<C: ConnectionTrait>(
    db: &C,
    row: Option<api_token::Model>,
) -> Result<Option<ApiToken>> {
    Ok(match row {
        Some(row) => with_scopes(db, vec![row]).await?.pop(),
        None => None,
    })
}

#[async_trait]
impl ApiTokenRepository for SeaOrmRepository {
    async fn create_api_token(&self, new: NewApiToken) -> Result<ApiToken> {
        let id = Uuid::now_v7();
        let txn = self.begin_write().await?;
        let row = api_token::ActiveModel {
            id: Set(id),
            name: Set(new.name),
            token_hash: Set(new.token_hash),
            created_by: Set(new.created_by),
            created_at: Set(Utc::now()),
            last_used_at: Set(None),
            expires_at: Set(new.expires_at),
            revoked_at: Set(None),
        }
        .insert(&txn)
        .await
        .map_err(map_db_err)?;
        let mut seen = std::collections::HashSet::new();
        let scopes: Vec<ApiScope> = new.scopes.into_iter().filter(|s| seen.insert(*s)).collect();
        for scope in &scopes {
            api_token_scope::ActiveModel {
                id: Set(Uuid::now_v7()),
                api_token_id: Set(id),
                object_kind: Set(scope.object.kind().as_str().into()),
                object_id: Set(scope.object.id()),
                level: Set(scope.level.as_str().into()),
            }
            .insert(&txn)
            .await
            .map_err(map_db_err)?;
        }
        txn.commit().await.map_err(map_db_err)?;
        Ok(from_row(row, scopes))
    }

    async fn list_api_tokens(&self, created_by: Option<Uuid>) -> Result<Vec<ApiToken>> {
        let mut query = api_token::Entity::find().order_by_desc(api_token::Column::CreatedAt);
        if let Some(user) = created_by {
            query = query.filter(api_token::Column::CreatedBy.eq(user));
        }
        let rows = query.all(self.connection()).await.map_err(map_db_err)?;
        with_scopes(self.connection(), rows).await
    }

    async fn find_api_token(&self, id: Uuid) -> Result<Option<ApiToken>> {
        let row = api_token::Entity::find_by_id(id)
            .one(self.connection())
            .await
            .map_err(map_db_err)?;
        one(self.connection(), row).await
    }

    async fn find_api_token_by_hash(&self, token_hash: &str) -> Result<Option<ApiToken>> {
        let row = api_token::Entity::find()
            .filter(api_token::Column::TokenHash.eq(token_hash))
            .one(self.connection())
            .await
            .map_err(map_db_err)?;
        one(self.connection(), row).await
    }

    async fn revoke_api_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<ApiToken> {
        let txn = self.begin_write().await?;
        let row = api_token::Entity::find_by_id(id)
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
        let token = one(&txn, Some(row))
            .await?
            .ok_or(PersistenceError::NotFound)?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(token)
    }

    async fn touch_api_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<()> {
        api_token::Entity::update_many()
            .col_expr(api_token::Column::LastUsedAt, at.into())
            .filter(api_token::Column::Id.eq(id))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        Ok(())
    }
}
