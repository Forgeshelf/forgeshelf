use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder,
};
use serde_json::{Value, json};
use shelf_core::access::{Grant, Object, ShelfAccess, Subject};
use shelf_core::model::{ForgeKind, PackageFormat};
use shelf_core::repository::{
    AccessRepository, ForgeInfo, ForgeRepository, PersistenceError, Result, SourceRepository,
    UserRepository,
};
use shelf_core::source::{PollRecord, SelectionRules, Source, SourceInput};
use shelf_core::user::{NewUser, User};
use uuid::Uuid;

use crate::db::{map_db_err, parse_enum};
use crate::entity::{forge, grant, shelf, source, user};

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

fn string_list(value: &Value) -> Result<Vec<String>> {
    serde_json::from_value(value.clone()).map_err(|e| PersistenceError::Mapping(e.to_string()))
}

fn to_u32(value: i32, field: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| PersistenceError::Mapping(format!("negative {field}")))
}

fn source_from_row(row: source::Model) -> Result<Source> {
    Ok(Source {
        id: row.id,
        forge_id: row.forge_id,
        owner: row.owner,
        repo: row.repo,
        enabled: row.enabled,
        rules: SelectionRules {
            formats: string_list(&row.formats)?
                .iter()
                .map(|f| parse_enum::<PackageFormat>(f))
                .collect::<Result<_>>()?,
            architectures: string_list(&row.architectures)?,
            include_pattern: row.include_pattern,
            exclude_pattern: row.exclude_pattern,
            keep_releases: row
                .keep_releases
                .map(|n| to_u32(n, "keep_releases"))
                .transpose()?,
            include_prereleases: row.include_prereleases,
        },
        poll_interval_secs: to_u32(row.poll_interval_secs, "poll_interval_secs")?,
        etag: row.etag,
        last_polled_at: row.last_polled_at,
        last_error: row.last_error,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// Copy the editable fields of `input` into `row`. Callers validate first,
/// so the numeric conversions cannot overflow.
fn apply_input(row: &mut source::ActiveModel, input: SourceInput) {
    let rules = input.rules;
    let formats: Vec<&str> = rules.formats.iter().map(|f| f.as_str()).collect();
    row.owner = Set(input.owner);
    row.repo = Set(input.repo);
    row.enabled = Set(input.enabled);
    row.formats = Set(json!(formats));
    row.architectures = Set(json!(rules.architectures));
    row.include_pattern = Set(rules.include_pattern);
    row.exclude_pattern = Set(rules.exclude_pattern);
    row.keep_releases = Set(rules
        .keep_releases
        .map(|n| i32::try_from(n).unwrap_or(i32::MAX)));
    row.include_prereleases = Set(rules.include_prereleases);
    row.poll_interval_secs = Set(i32::try_from(input.poll_interval_secs).unwrap_or(i32::MAX));
    row.updated_at = Set(Utc::now());
}

#[async_trait]
impl SourceRepository for SeaOrmRepository {
    async fn forge_id(&self, kind: ForgeKind) -> Result<Uuid> {
        forge::Entity::find()
            .filter(forge::Column::Kind.eq(kind.as_str()))
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .map(|f| f.id)
            .ok_or(PersistenceError::NotFound)
    }

    async fn list_sources(&self) -> Result<Vec<Source>> {
        source::Entity::find()
            .order_by_asc(source::Column::Owner)
            .order_by_asc(source::Column::Repo)
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(source_from_row)
            .collect()
    }

    async fn find_source(&self, id: Uuid) -> Result<Option<Source>> {
        source::Entity::find_by_id(id)
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .map(source_from_row)
            .transpose()
    }

    async fn create_source(&self, forge_id: Uuid, input: SourceInput) -> Result<Source> {
        let now = Utc::now();
        let mut row = source::ActiveModel {
            id: Set(Uuid::now_v7()),
            forge_id: Set(forge_id),
            etag: Set(None),
            last_polled_at: Set(None),
            last_error: Set(None),
            created_at: Set(now),
            ..Default::default()
        };
        apply_input(&mut row, input);
        source_from_row(row.insert(&self.conn).await.map_err(map_db_err)?)
    }

    async fn update_source(&self, id: Uuid, input: SourceInput) -> Result<Source> {
        let existing = source::Entity::find_by_id(id)
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let repo_changed = existing.owner != input.owner || existing.repo != input.repo;
        let mut row: source::ActiveModel = existing.into();
        apply_input(&mut row, input);
        if repo_changed {
            // Another repository: its releases have nothing to do with the
            // cached ETag.
            row.etag = Set(None);
        }
        source_from_row(row.update(&self.conn).await.map_err(map_db_err)?)
    }

    async fn delete_source(&self, id: Uuid) -> Result<()> {
        let result = source::Entity::delete_by_id(id)
            .exec(&self.conn)
            .await
            .map_err(map_db_err)?;
        if result.rows_affected == 0 {
            return Err(PersistenceError::NotFound);
        }
        Ok(())
    }

    async fn record_poll(
        &self,
        id: Uuid,
        at: chrono::DateTime<Utc>,
        record: PollRecord,
    ) -> Result<()> {
        let existing = source::Entity::find_by_id(id)
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let mut row: source::ActiveModel = existing.into();
        row.last_polled_at = Set(Some(at));
        match record {
            PollRecord::Unchanged => row.last_error = Set(None),
            PollRecord::Changed { etag } => {
                row.etag = Set(etag);
                row.last_error = Set(None);
            }
            PollRecord::Failed { message } => row.last_error = Set(Some(message)),
        }
        row.update(&self.conn).await.map_err(map_db_err)?;
        Ok(())
    }
}

#[async_trait]
impl ForgeRepository for SeaOrmRepository {
    async fn find_forge(&self, kind: ForgeKind) -> Result<ForgeInfo> {
        let row = forge::Entity::find()
            .filter(forge::Column::Kind.eq(kind.as_str()))
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        Ok(ForgeInfo {
            id: row.id,
            kind: parse_enum(&row.kind)?,
            base_url: row.base_url,
        })
    }
}
