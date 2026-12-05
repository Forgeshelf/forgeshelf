use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
};
use shelf_core::access::{Grant, Object, ShelfAccess, Subject};
use shelf_core::repository::{AccessRepository, Result, UserRepository};
use shelf_core::user::{NewUser, User};
use uuid::Uuid;

use crate::db::{map_db_err, parse_enum};
use crate::entity::{grant, shelf, user};

/// Repository implementation over a sea-orm connection pool (cheap to clone).
#[derive(Clone)]
pub struct SeaOrmRepository {
    conn: DatabaseConnection,
}

impl SeaOrmRepository {
    pub fn new(conn: DatabaseConnection) -> Self {
        Self { conn }
    }

    pub fn connection(&self) -> &DatabaseConnection {
        &self.conn
    }
}

fn user_from_row(row: user::Model) -> Result<User> {
    Ok(User {
        id: row.id,
        username: row.username,
        display_name: row.display_name,
        password_hash: row.password_hash,
        role: parse_enum(&row.role)?,
        created_at: row.created_at,
        updated_at: row.updated_at,
        disabled_at: row.disabled_at,
    })
}

#[async_trait]
impl UserRepository for SeaOrmRepository {
    async fn count_users(&self) -> Result<u64> {
        user::Entity::find()
            .count(&self.conn)
            .await
            .map_err(map_db_err)
    }

    async fn find_user(&self, id: Uuid) -> Result<Option<User>> {
        user::Entity::find_by_id(id)
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .map(user_from_row)
            .transpose()
    }

    async fn find_user_by_username(&self, username: &str) -> Result<Option<User>> {
        user::Entity::find()
            .filter(user::Column::Username.eq(username))
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .map(user_from_row)
            .transpose()
    }

    async fn create_user(&self, new: NewUser) -> Result<User> {
        let now = Utc::now();
        let row = user::ActiveModel {
            id: Set(Uuid::now_v7()),
            username: Set(new.username),
            display_name: Set(new.display_name),
            password_hash: Set(new.password_hash),
            role: Set(new.role.as_str().to_owned()),
            created_at: Set(now),
            updated_at: Set(now),
            disabled_at: Set(None),
        }
        .insert(&self.conn)
        .await
        .map_err(map_db_err)?;
        user_from_row(row)
    }
}

#[async_trait]
impl AccessRepository for SeaOrmRepository {
    async fn list_grants(&self) -> Result<Vec<Grant>> {
        grant::Entity::find()
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|row| {
                Ok(Grant {
                    subject: Subject::from_parts(parse_enum(&row.subject_kind)?, row.subject_id),
                    object: Object::from_parts(parse_enum(&row.object_kind)?, row.object_id),
                    level: parse_enum(&row.level)?,
                })
            })
            .collect()
    }

    async fn list_shelf_access(&self) -> Result<Vec<ShelfAccess>> {
        shelf::Entity::find()
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|row| {
                Ok(ShelfAccess {
                    id: row.id,
                    visibility: parse_enum(&row.visibility)?,
                })
            })
            .collect()
    }
}
