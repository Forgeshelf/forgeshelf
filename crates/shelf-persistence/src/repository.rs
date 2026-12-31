use async_trait::async_trait;
use chrono::Utc;
use std::collections::{HashMap, HashSet};

use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect, TransactionTrait,
};
use serde_json::{Value, json};
use shelf_core::access::{Grant, Object, ShelfAccess, Subject, TokenCreator};
use shelf_core::event::{Event, EventPayload, NewEvent, ReleasePublished};
use shelf_core::model::{ForgeKind, PackageFormat};
use shelf_core::model::{GrantLevel, Role, SubjectKind};
use shelf_core::recipe::{BUILT_PREFIX, parse_built_id};
use shelf_core::release::{Asset, AssetData, Release, ReleaseData, SyncReport};
use shelf_core::repository::{
    AccessRepository, EventRepository, ForgeInfo, ForgeRepository, PersistenceError,
    ReleaseRepository, Result, SourceRepository, UserRepository,
};
use shelf_core::source::{PollRecord, SelectionRules, Source, SourceInput, same_repository};
use shelf_core::user::{ExternalIdentity, NewExternalUser, NewUser, User, UserUpdate};
use uuid::Uuid;

use crate::db::{map_db_err, parse_enum};
use crate::entity::{
    asset, cache_proof, event, forge, grant, package_meta, read_token, recipe, release, shelf,
    source, user,
};

/// Repository implementation over a sea-orm connection pool (cheap to clone).
#[derive(Clone)]
pub struct SeaOrmRepository {
    conn: DatabaseConnection,
    keyring: Option<std::sync::Arc<crate::secrets::Keyring>>,
}

impl SeaOrmRepository {
    pub fn new(conn: DatabaseConnection) -> Self {
        Self {
            conn,
            keyring: None,
        }
    }

    /// Secrets are sealed with `keyring` from now on.
    pub fn with_keyring(mut self, keyring: crate::secrets::Keyring) -> Self {
        self.keyring = Some(std::sync::Arc::new(keyring));
        self
    }

    pub(crate) fn keyring(&self) -> Option<&crate::secrets::Keyring> {
        self.keyring.as_deref()
    }

    pub fn connection(&self) -> &DatabaseConnection {
        &self.conn
    }

    /// A transaction that reads then writes. On SQLite it takes the write
    /// lock at `BEGIN` (`IMMEDIATE`): a deferred one would fail at its first
    /// write when another connection committed meanwhile, whatever the busy
    /// timeout. Other backends ignore the mode.
    pub(crate) async fn begin_write(&self) -> Result<sea_orm::DatabaseTransaction> {
        self.conn
            .begin_with_options(sea_orm::TransactionOptions {
                isolation_level: None,
                access_mode: None,
                sqlite_transaction_mode: Some(sea_orm::SqliteTransactionMode::Immediate),
            })
            .await
            .map_err(map_db_err)
    }

    /// Same, at read committed on PostgreSQL: each statement reads the
    /// rows committed before it, which the cache's row locks rely on.
    pub(crate) async fn begin_write_read_committed(&self) -> Result<sea_orm::DatabaseTransaction> {
        let postgres = sea_orm::ConnectionTrait::get_database_backend(&self.conn)
            == sea_orm::DbBackend::Postgres;
        self.conn
            .begin_with_options(sea_orm::TransactionOptions {
                isolation_level: postgres.then_some(sea_orm::IsolationLevel::ReadCommitted),
                access_mode: None,
                sqlite_transaction_mode: Some(sea_orm::SqliteTransactionMode::Immediate),
            })
            .await
            .map_err(map_db_err)
    }
}

/// The active administrators, locked in id order until the transaction
/// ends: two concurrent demotions cannot both see the other one still
/// there (PostgreSQL; SQLite transactions writing run one at a time).
pub(crate) async fn locked_active_admins(txn: &sea_orm::DatabaseTransaction) -> Result<Vec<Uuid>> {
    Ok(user::Entity::find()
        .filter(user::Column::Role.eq(Role::Admin.as_str()))
        .filter(user::Column::DisabledAt.is_null())
        .order_by_asc(user::Column::Id)
        .lock_exclusive()
        .all(txn)
        .await
        .map_err(map_db_err)?
        .into_iter()
        .map(|u| u.id)
        .collect())
}

pub(crate) fn user_from_row(row: user::Model) -> Result<User> {
    Ok(User {
        id: row.id,
        username: row.username,
        display_name: row.display_name,
        password_hash: row.password_hash,
        role: parse_enum(&row.role)?,
        created_at: row.created_at,
        updated_at: row.updated_at,
        disabled_at: row.disabled_at,
        external: match (row.provider, row.external_id) {
            (Some(provider), Some(subject)) => Some(ExternalIdentity { provider, subject }),
            _ => None,
        },
        role_pinned: row.role_pinned,
        session_epoch: row.session_epoch,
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
            provider: sea_orm::ActiveValue::Set(None),
            external_id: sea_orm::ActiveValue::Set(None),
            role_pinned: sea_orm::ActiveValue::Set(false),
            session_epoch: Set(0),
        }
        .insert(&self.conn)
        .await
        .map_err(map_db_err)?;
        user_from_row(row)
    }

    async fn list_users(&self) -> Result<Vec<User>> {
        user::Entity::find()
            .order_by_asc(user::Column::Username)
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(user_from_row)
            .collect()
    }

    async fn find_user_by_external(&self, identity: &ExternalIdentity) -> Result<Option<User>> {
        user::Entity::find()
            .filter(user::Column::Provider.eq(identity.provider.as_str()))
            .filter(user::Column::ExternalId.eq(identity.subject.as_str()))
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .map(user_from_row)
            .transpose()
    }

    async fn create_external_user(&self, new: NewExternalUser) -> Result<User> {
        let now = Utc::now();
        let row = user::ActiveModel {
            id: Set(Uuid::now_v7()),
            username: Set(new.username),
            display_name: Set(new.display_name),
            // No password: no hash matches the empty string.
            password_hash: Set(String::new()),
            role: Set(new.role.as_str().to_owned()),
            created_at: Set(now),
            updated_at: Set(now),
            disabled_at: Set(None),
            provider: Set(Some(new.identity.provider)),
            external_id: Set(Some(new.identity.subject)),
            role_pinned: Set(false),
            session_epoch: Set(0),
        }
        .insert(&self.conn)
        .await
        .map_err(map_db_err)?;
        user_from_row(row)
    }

    async fn link_external_identity(
        &self,
        user_id: Uuid,
        identity: Option<ExternalIdentity>,
        clear_password: bool,
    ) -> Result<User> {
        let txn = self.begin_write().await?;
        let row = user::Entity::find_by_id(user_id)
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        // Unlinked or linked elsewhere: the old provider's grants go.
        if let Some(old) = row.provider.clone()
            && identity.as_ref().is_none_or(|i| i.provider != old)
        {
            grant::Entity::delete_many()
                .filter(grant::Column::SubjectKind.eq(SubjectKind::User.as_str()))
                .filter(grant::Column::SubjectId.eq(user_id))
                .filter(grant::Column::Origin.eq(old))
                .exec(&txn)
                .await
                .map_err(map_db_err)?;
        }
        let mut update = user::Entity::update_many();
        if clear_password && identity.is_some() {
            update = update.col_expr(user::Column::PasswordHash, Expr::value(String::new()));
        }
        update
            .col_expr(
                user::Column::Provider,
                Expr::value(identity.as_ref().map(|i| i.provider.clone())),
            )
            .col_expr(
                user::Column::ExternalId,
                Expr::value(identity.map(|i| i.subject)),
            )
            .col_expr(user::Column::UpdatedAt, Expr::value(Utc::now()))
            .col_expr(
                user::Column::SessionEpoch,
                sea_orm::ExprTrait::add(Expr::col(user::Column::SessionEpoch), 1),
            )
            .filter(user::Column::Id.eq(user_id))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let row = user::Entity::find_by_id(user_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        txn.commit().await.map_err(map_db_err)?;
        user_from_row(row)
    }

    async fn update_user(
        &self,
        id: Uuid,
        update: UserUpdate,
        at: chrono::DateTime<Utc>,
    ) -> Result<User> {
        let txn = self.begin_write().await?;
        let admins = locked_active_admins(&txn).await?;
        let row = user::Entity::find_by_id(id)
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        if update.password_hash.is_some() && update.local_password_only && row.provider.is_some() {
            return Err(PersistenceError::Conflict(
                "the account was linked to an identity meanwhile".into(),
            ));
        }
        let stays_admin = update.role == Role::Admin && !update.disabled;
        if !stays_admin && admins == [id] {
            return Err(PersistenceError::LastAdmin);
        }
        let disabled_at = match (update.disabled, row.disabled_at) {
            (true, Some(since)) => Some(since),
            (true, None) => Some(at),
            (false, _) => None,
        };
        let ends_sessions = update.password_hash.is_some() || disabled_at != row.disabled_at;
        let epoch = row.session_epoch;
        let mut active: user::ActiveModel = row.into();
        if ends_sessions {
            active.session_epoch = Set(epoch + 1);
        }
        active.display_name = Set(update.display_name);
        active.role = Set(update.role.as_str().to_owned());
        active.disabled_at = Set(disabled_at);
        active.updated_at = Set(at);
        if let Some(hash) = update.password_hash {
            active.password_hash = Set(hash);
        }
        if let Some(pinned) = update.role_pinned {
            active.role_pinned = Set(pinned);
        }
        let row = active.update(&txn).await.map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        user_from_row(row)
    }

    async fn end_sessions(&self, id: Uuid) -> Result<()> {
        let done = user::Entity::update_many()
            .col_expr(
                user::Column::SessionEpoch,
                sea_orm::ExprTrait::add(Expr::col(user::Column::SessionEpoch), 1),
            )
            .filter(user::Column::Id.eq(id))
            .exec(&self.conn)
            .await
            .map_err(map_db_err)?;
        if done.rows_affected == 0 {
            return Err(PersistenceError::NotFound);
        }
        Ok(())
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

    async fn replace_user_grants(
        &self,
        user: Uuid,
        grants: Vec<(Object, GrantLevel)>,
        by: Uuid,
    ) -> Result<()> {
        let subject = Subject::User(user);
        let txn = self.begin_write().await?;
        // Grants given by hand only: those from a provider follow its rules.
        grant::Entity::delete_many()
            .filter(grant::Column::SubjectKind.eq(subject.kind().as_str()))
            .filter(grant::Column::SubjectId.eq(user))
            .filter(grant::Column::Origin.eq("local"))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let now = Utc::now();
        for (object, level) in grants {
            grant::ActiveModel {
                id: Set(Uuid::now_v7()),
                subject_kind: Set(subject.kind().as_str().to_owned()),
                subject_id: Set(user),
                object_kind: Set(object.kind().as_str().to_owned()),
                object_id: Set(object.id()),
                level: Set(level.as_str().to_owned()),
                created_by: Set(Some(by)),
                origin: sea_orm::ActiveValue::Set("local".into()),
                created_at: Set(now),
            }
            .insert(&txn)
            .await
            .map_err(map_db_err)?;
        }
        txn.commit().await.map_err(map_db_err)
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

    async fn list_token_creators(&self) -> Result<Vec<TokenCreator>> {
        let users: std::collections::HashMap<Uuid, user::Model> = user::Entity::find()
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|u| (u.id, u))
            .collect();
        let admin = Role::Admin.as_str();
        Ok(read_token::Entity::find()
            .filter(read_token::Column::RevokedAt.is_null())
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            // A token whose creator is gone has none: it reads nothing.
            .filter_map(|t| {
                let creator = users.get(&t.created_by)?;
                Some(TokenCreator {
                    token: t.id,
                    user: creator.id,
                    admin: creator.role == admin,
                    disabled: creator.disabled_at.is_some(),
                })
            })
            .collect())
    }
}

fn string_list(value: &Value) -> Result<Vec<String>> {
    serde_json::from_value(value.clone()).map_err(|e| PersistenceError::Mapping(e.to_string()))
}

fn to_u32(value: i32, field: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| PersistenceError::Mapping(format!("negative {field}")))
}

impl SeaOrmRepository {
    /// Sets whether a source is private, and nothing else: a concurrent
    /// edit of its other fields is kept.
    pub async fn set_source_private(&self, id: Uuid, private: bool) -> Result<()> {
        set_private(&self.conn, id, private, version_now()).await
    }

    /// `update_source`, and with `privacy`, whether it is private, in one
    /// transaction with the cache proofs the change voids: a failure leaves
    /// all of them as they were. A source no longer as private as
    /// `privacy.expected` (switched meanwhile) is a `Conflict`, and nothing
    /// changes, unless it was switched to `privacy.private` already.
    /// A source that no longer matches `expected` is a `Conflict` too.
    /// Returns the source and the switch made, if any.
    pub async fn update_source_with_privacy(
        &self,
        id: Uuid,
        input: SourceInput,
        privacy: Option<PrivacySwitch>,
        expected: Option<&ExpectedSource>,
    ) -> Result<(Source, Option<bool>)> {
        // Read committed: what `refuse_watched` reads after its lock is current.
        let txn = self.begin_write_read_committed().await?;
        let existing = source::Entity::find_by_id(id)
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        if expected.is_some_and(|e| !e.matches(&existing)) {
            return Err(PersistenceError::Conflict(SOURCE_CHANGED.into()));
        }
        let was_private = existing.private;
        if privacy.is_some_and(|p| p.expected != was_private && p.private != was_private) {
            return Err(PersistenceError::Conflict(
                "the source was made private or public meanwhile, reload and retry".into(),
            ));
        }
        let before = (
            existing.forge_id,
            existing.owner.clone(),
            existing.repo.clone(),
        );
        let moves = !same_repository((&input.owner, &input.repo), (&before.1, &before.2));
        if moves {
            refuse_watched(&txn, before.0, &input.owner, &input.repo, Some(id)).await?;
        }
        let mut row: source::ActiveModel = existing.into();
        apply_input(&mut row, input);
        // Changed below, by `set_private` (`set_source_private` too) or by
        // `record_visibility_check` only.
        row.private = sea_orm::ActiveValue::Unchanged(was_private);
        // Decided now, for the repository it watches from now on: the check
        // of sources from before private sources must not undo it.
        if privacy.is_some_and(|p| moves || p.private != p.expected) {
            row.visibility_checked = Set(true);
        } else if privacy.is_none() && moves {
            // Moved without deciding: the next start asks the forge.
            row.visibility_checked = Set(false);
        }
        // New rules may need releases the last list did not include (more
        // kept releases, another repository): fetch the full list again.
        row.etag = Set(None);
        let mut updated = row.update(&txn).await.map_err(map_db_err)?;
        if moves {
            forget_proofs(&txn, before.0, Some((&before.1, &before.2))).await?;
            // The history of the former repository is not the source's own
            // any more: like a deleted source's, only instance readers see it.
            event::Entity::update_many()
                .col_expr(event::Column::SourceId, Expr::value(Option::<Uuid>::None))
                .filter(event::Column::SourceId.eq(id))
                .exec(&txn)
                .await
                .map_err(map_db_err)?;
            // Nor are its releases: hidden now, not at the first poll of the
            // new repository, so that no publication meanwhile lists them
            // with the new repository's visibility. Kept for the snapshots
            // listing them, as a release gone from the forge, under an id no
            // forge release matches: a release of the new repository with the
            // same id (GitLab uses the tag) must never revive one, built
            // packages included.
            let former = release::Entity::find()
                .filter(release::Column::SourceId.eq(id))
                .all(&txn)
                .await
                .map_err(map_db_err)?;
            for row in former {
                if row.forge_release_id.starts_with(MOVED_RELEASE) {
                    continue;
                }
                let marker = format!("{MOVED_RELEASE}{}", row.id);
                let hidden = row.removed_at.unwrap_or(updated.updated_at);
                let mut active: release::ActiveModel = row.into();
                active.removed_at = Set(Some(hidden));
                active.forge_release_id = Set(marker);
                active.update(&txn).await.map_err(map_db_err)?;
            }
            // Headers parsed from the former repository's files are not to be
            // reused for the new one's.
            package_meta::Entity::delete_many()
                .filter(package_meta::Column::Scope.eq(id.to_string()))
                .exec(&txn)
                .await
                .map_err(map_db_err)?;
        }
        let switched = privacy
            .map(|p| p.private)
            .filter(|private| *private != was_private);
        if let Some(private) = switched {
            set_private(&txn, id, private, updated.updated_at).await?;
            updated.private = private;
        }
        txn.commit().await.map_err(map_db_err)?;
        Ok((source_from_row(updated)?, switched))
    }

    /// Sources whose forge was never asked whether they are private.
    pub async fn sources_with_unchecked_visibility(&self) -> Result<Vec<Source>> {
        source::Entity::find()
            .filter(source::Column::VisibilityChecked.eq(false))
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(source_from_row)
            .collect()
    }

    /// Records the answer once: `private` makes the source private, and
    /// nothing ever makes it public. Already checked: left alone.
    pub async fn record_visibility_check(&self, id: Uuid, private: bool) -> Result<()> {
        let mut update = source::Entity::update_many()
            .col_expr(source::Column::VisibilityChecked, Expr::value(true))
            .filter(source::Column::Id.eq(id))
            .filter(source::Column::VisibilityChecked.eq(false));
        if private {
            update = mark_republish(update.col_expr(source::Column::Private, Expr::value(true)));
        }
        update.exec(&self.conn).await.map_err(map_db_err)?;
        Ok(())
    }

    /// Sources made private whose removal from every public index is not
    /// confirmed yet, with the generation read: a mark written again after
    /// this read is told apart from it.
    pub async fn sources_pending_republish(&self) -> Result<Vec<RepublishMark>> {
        Ok(source::Entity::find()
            .filter(source::Column::RepublishPending.eq(true))
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|s| RepublishMark {
                id: s.id,
                generation: s.republish_generation,
            })
            .collect())
    }

    /// After a complete publication that started once `marks` were read:
    /// a source changed since keeps its mark, the next round decides.
    pub async fn clear_republish_pending(&self, marks: &[RepublishMark]) -> Result<()> {
        for mark in marks {
            source::Entity::update_many()
                .col_expr(source::Column::RepublishPending, Expr::value(false))
                .filter(source::Column::Id.eq(mark.id))
                .filter(source::Column::RepublishGeneration.eq(mark.generation))
                .exec(&self.conn)
                .await
                .map_err(map_db_err)?;
        }
        Ok(())
    }
}

/// Whether an update makes a source private or public, from what the
/// caller read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrivacySwitch {
    /// Whether the source was private when the caller decided.
    pub expected: bool,
    pub private: bool,
}

/// Prefix of the `forge_release_id` of releases a move left behind.
pub(crate) const MOVED_RELEASE: &str = "moved:";

/// The releases a move did not leave behind.
pub(crate) fn not_moved() -> sea_orm::sea_query::SimpleExpr {
    release::Column::ForgeReleaseId.not_like(format!("{MOVED_RELEASE}%"))
}

pub const SOURCE_CHANGED: &str = "the source was changed meanwhile, reload and retry";

/// What the caller read of a source before deciding an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedSource {
    pub owner: String,
    pub repo: String,
    /// The version the client edited, when it sent one.
    pub updated_at: Option<chrono::DateTime<Utc>>,
}

impl ExpectedSource {
    fn matches(&self, row: &source::Model) -> bool {
        same_repository((&row.owner, &row.repo), (&self.owner, &self.repo))
            && self
                .updated_at
                .is_none_or(|at| at.timestamp_micros() == row.updated_at.timestamp_micros())
    }
}

/// A source made private, as read before a publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepublishMark {
    pub id: Uuid,
    pub generation: i64,
}

async fn set_private<C: sea_orm::ConnectionTrait>(
    conn: &C,
    id: Uuid,
    private: bool,
    at: chrono::DateTime<Utc>,
) -> Result<()> {
    let mut update = source::Entity::update_many()
        .col_expr(source::Column::Private, Expr::value(private))
        .col_expr(source::Column::UpdatedAt, Expr::value(at))
        .filter(source::Column::Id.eq(id));
    if private {
        update = mark_republish(update);
    }
    let done = update.exec(conn).await.map_err(map_db_err)?;
    if done.rows_affected == 0 {
        return Err(PersistenceError::NotFound);
    }
    Ok(())
}

/// Sets the republication mark, as a new generation.
fn mark_republish(
    update: sea_orm::UpdateMany<source::Entity>,
) -> sea_orm::UpdateMany<source::Entity> {
    update
        .col_expr(source::Column::RepublishPending, Expr::value(true))
        .col_expr(
            source::Column::RepublishGeneration,
            sea_orm::ExprTrait::add(Expr::col(source::Column::RepublishGeneration), 1),
        )
}

/// The source rows still watching the repository `source` was read with.
fn watching(source: &Source) -> sea_orm::Condition {
    watching_repo(source.forge_id, &source.owner, &source.repo)
}

/// The source rows watching `owner/repo` on the forge `forge_id`.
pub(crate) fn watching_repo(forge_id: Uuid, owner: &str, repo: &str) -> sea_orm::Condition {
    sea_orm::Condition::all()
        .add(source::Column::ForgeId.eq(forge_id))
        .add(named(source::Column::Owner, owner))
        .add(named(source::Column::Repo, repo))
}

/// `column` holds `name`, whatever the case (see `same_repository`).
fn named(
    column: impl sea_orm::sea_query::IntoColumnRef,
    name: &str,
) -> sea_orm::sea_query::SimpleExpr {
    sea_orm::ExprTrait::eq(
        Expr::expr(sea_orm::sea_query::Func::lower(Expr::col(column))),
        name.to_ascii_lowercase(),
    )
}

/// Advisory lock class (two-key form) serialising, per forge, the
/// sources claiming a repository.
const REPOSITORY_CLAIMS: i32 = 0x666f_7267;

/// `UniqueViolation` when another source watches `owner/repo` on the
/// forge, in any case, before the write: `uq_sources_repo_nocase` refuses
/// it too, for any write path.
async fn refuse_watched(
    txn: &sea_orm::DatabaseTransaction,
    forge_id: Uuid,
    owner: &str,
    repo: &str,
    except: Option<Uuid>,
) -> Result<()> {
    // On PostgreSQL, claims of one forge take turns so that the check below
    // answers before `uq_sources_repo_nocase` refuses a concurrent claim.
    // SQLite writers run one at a time.
    if sea_orm::ConnectionTrait::get_database_backend(txn) == sea_orm::DbBackend::Postgres {
        let bytes = forge_id.as_bytes();
        let key = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        sea_orm::ConnectionTrait::query_one_raw(
            txn,
            sea_orm::Statement::from_string(
                sea_orm::DbBackend::Postgres,
                format!("SELECT pg_advisory_xact_lock({REPOSITORY_CLAIMS}, {key})"),
            ),
        )
        .await
        .map_err(map_db_err)?;
    }
    let mut query = source::Entity::find()
        .filter(source::Column::ForgeId.eq(forge_id))
        .filter(named(source::Column::Owner, owner))
        .filter(named(source::Column::Repo, repo));
    if let Some(id) = except {
        query = query.filter(source::Column::Id.ne(id));
    }
    if query.one(txn).await.map_err(map_db_err)?.is_some() {
        return Err(PersistenceError::UniqueViolation(
            "this repository is already watched".into(),
        ));
    }
    Ok(())
}

/// `source`, locked until the transaction ends, if it still watches the
/// repository it was read with.
async fn lock_if_watching(txn: &sea_orm::DatabaseTransaction, source: &Source) -> Result<bool> {
    Ok(source::Entity::find_by_id(source.id)
        .filter(watching(source))
        .lock(sea_orm::sea_query::LockType::NoKeyUpdate)
        .one(txn)
        .await
        .map_err(map_db_err)?
        .is_some())
}

fn source_from_row(row: source::Model) -> Result<Source> {
    Ok(Source {
        id: row.id,
        forge_id: row.forge_id,
        owner: row.owner,
        repo: row.repo,
        enabled: row.enabled,
        private: row.private,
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

/// A source's `updated_at`, which clients send back as the version they
/// edited: at the precision every backend keeps.
fn version_now() -> chrono::DateTime<Utc> {
    chrono::SubsecRound::trunc_subsecs(Utc::now(), 6)
}

/// Copy the editable fields of `input` into `row`. Callers validate first,
/// so the numeric conversions cannot overflow.
fn apply_input(row: &mut source::ActiveModel, input: SourceInput) {
    let rules = input.rules;
    let formats: Vec<&str> = rules.formats.iter().map(|f| f.as_str()).collect();
    row.owner = Set(input.owner);
    row.repo = Set(input.repo);
    row.enabled = Set(input.enabled);
    row.private = Set(input.private);
    row.formats = Set(json!(formats));
    row.architectures = Set(json!(rules.architectures));
    row.include_pattern = Set(rules.include_pattern);
    row.exclude_pattern = Set(rules.exclude_pattern);
    row.keep_releases = Set(rules
        .keep_releases
        .map(|n| i32::try_from(n).unwrap_or(i32::MAX)));
    row.include_prereleases = Set(rules.include_prereleases);
    row.poll_interval_secs = Set(i32::try_from(input.poll_interval_secs).unwrap_or(i32::MAX));
    row.updated_at = Set(version_now());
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
            visibility_checked: Set(true),
            created_at: Set(now),
            ..Default::default()
        };
        let txn = self.begin_write_read_committed().await?;
        refuse_watched(&txn, forge_id, &input.owner, &input.repo, None).await?;
        apply_input(&mut row, input);
        let row = row.insert(&txn).await.map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
        source_from_row(row)
    }

    async fn update_source(&self, id: Uuid, input: SourceInput) -> Result<Source> {
        Ok(self
            .update_source_with_privacy(id, input, None, None)
            .await?
            .0)
    }

    async fn delete_source(&self, id: Uuid) -> Result<()> {
        let txn = self.begin_write().await?;
        // Locked: a concurrent move commits before or after, never between
        // this read and the proofs forgotten.
        let existing = source::Entity::find_by_id(id)
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let result = source::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        if result.rows_affected == 0 {
            return Err(PersistenceError::NotFound);
        }
        forget_proofs(
            &txn,
            existing.forge_id,
            Some((&existing.owner, &existing.repo)),
        )
        .await?;
        txn.commit().await.map_err(map_db_err)
    }

    async fn record_poll(
        &self,
        source: &Source,
        at: chrono::DateTime<Utc>,
        record: PollRecord,
    ) -> Result<()> {
        let txn = self.begin_write().await?;
        let Some(row) = source::Entity::find_by_id(source.id)
            .filter(watching(source))
            .lock(sea_orm::sea_query::LockType::NoKeyUpdate)
            .one(&txn)
            .await
            .map_err(map_db_err)?
        else {
            let exists = source::Entity::find_by_id(source.id)
                .one(&txn)
                .await
                .map_err(map_db_err)?
                .is_some();
            return if exists {
                Ok(())
            } else {
                Err(PersistenceError::NotFound)
            };
        };
        // Edited during the poll: the ETag it cleared stays cleared, so the
        // next poll fetches the full list under the new rules.
        let edited = row.updated_at.timestamp_micros() != source.updated_at.timestamp_micros();
        let mut active: source::ActiveModel = row.into();
        active.last_polled_at = Set(Some(at));
        match record {
            PollRecord::Unchanged => active.last_error = Set(None),
            PollRecord::Changed { etag } => {
                if !edited {
                    active.etag = Set(etag);
                }
                active.last_error = Set(None);
            }
            PollRecord::Failed { message } => active.last_error = Set(Some(message)),
        }
        active.update(&txn).await.map_err(map_db_err)?;
        txn.commit().await.map_err(map_db_err)?;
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
        forge_from_row(row)
    }

    async fn list_forges(&self) -> Result<Vec<ForgeInfo>> {
        forge::Entity::find()
            .order_by_asc(forge::Column::CreatedAt)
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(forge_from_row)
            .collect()
    }

    async fn upsert_forge(&self, kind: ForgeKind, name: &str, base_url: &str) -> Result<ForgeInfo> {
        // The change and the proofs it voids together: a failure leaves
        // both, and the next start tries again.
        let txn = self.begin_write().await?;
        let existing = forge::Entity::find()
            .all(&txn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .find(|f| f.name.eq_ignore_ascii_case(name));
        let now = Utc::now();
        let row = match existing {
            Some(row) if row.kind == kind.as_str() && row.base_url == base_url => row,
            Some(row) => {
                let id = row.id;
                let mut active: forge::ActiveModel = row.into();
                active.kind = Set(kind.as_str().to_owned());
                active.base_url = Set(base_url.to_owned());
                active.updated_at = Set(now);
                let row = active.update(&txn).await.map_err(map_db_err)?;
                // Another upstream: what its repositories proved no longer holds.
                forget_proofs(&txn, id, None).await?;
                row
            }
            None => forge::ActiveModel {
                id: Set(Uuid::now_v7()),
                kind: Set(kind.as_str().to_owned()),
                name: Set(name.to_owned()),
                base_url: Set(base_url.to_owned()),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(&txn)
            .await
            .map_err(map_db_err)?,
        };
        txn.commit().await.map_err(map_db_err)?;
        forge_from_row(row)
    }
}

/// Forgets the cache proofs of a forge's repositories, or of one of them.
async fn forget_proofs<C: sea_orm::ConnectionTrait>(
    conn: &C,
    forge_id: Uuid,
    repo: Option<(&str, &str)>,
) -> Result<()> {
    let mut delete =
        cache_proof::Entity::delete_many().filter(cache_proof::Column::ForgeId.eq(forge_id));
    if let Some((owner, name)) = repo {
        delete = delete
            .filter(named(cache_proof::Column::Owner, owner))
            .filter(named(cache_proof::Column::Repo, name));
    }
    delete.exec(conn).await.map_err(map_db_err)?;
    Ok(())
}

fn forge_from_row(row: forge::Model) -> Result<ForgeInfo> {
    Ok(ForgeInfo {
        id: row.id,
        kind: parse_enum(&row.kind)?,
        name: row.name,
        base_url: row.base_url,
    })
}

fn to_i64(size: u64) -> i64 {
    i64::try_from(size).unwrap_or(i64::MAX)
}

/// Drop the built packages a release must not publish. Per release, input
/// (raw asset SHA-256), architecture and format, the newest revision built
/// so far, from the recipe's `published_from` up to its current revision,
/// so a failed rebuild keeps the working package; and only while the
/// current recipe still makes one of the release's raw assets with those
/// bytes the input of that architecture and format. None without a
/// recipe. Older revisions stay stored for the snapshots listing them.
fn published_built(
    assets: Vec<asset::Model>,
    current: Option<(u32, u32, shelf_core::recipe::AssetMatcher)>,
) -> Vec<asset::Model> {
    use std::collections::HashMap;
    type Slot<'a> = (Uuid, &'a str, &'a str, Option<&'a str>);
    fn slot(a: &asset::Model) -> Option<(Slot<'_>, u32)> {
        let id = parse_built_id(&a.forge_asset_id)?;
        Some((
            (a.release_id, id.input, id.architecture, a.format.as_deref()),
            id.revision,
        ))
    }
    let mut newest: HashMap<Slot<'_>, u32> = HashMap::new();
    if let Some((current, floor, matcher)) = &current {
        // (release, input bytes, architecture, format) the recipe builds
        // today: a pattern scoped to a format takes that format's input.
        let wanted: HashSet<Slot<'_>> = assets
            .iter()
            .filter(|a| a.format.as_deref() == Some(PackageFormat::Raw.as_str()))
            .flat_map(|a| {
                shelf_core::recipe::RECIPE_FORMATS
                    .iter()
                    .filter_map(move |&format| {
                        let arch = matcher.architecture_for(&a.name, format)?;
                        Some((
                            a.release_id,
                            a.sha256.as_deref()?,
                            arch,
                            Some(format.as_str()),
                        ))
                    })
            })
            .collect();
        for (key, rev) in assets.iter().filter_map(slot) {
            if rev <= *current && rev >= *floor && wanted.contains(&key) {
                let best = newest.entry(key).or_default();
                *best = (*best).max(rev);
            }
        }
    }
    let keep: HashSet<Uuid> = assets
        .iter()
        .filter(|a| match slot(a) {
            None => !a.forge_asset_id.starts_with(BUILT_PREFIX),
            Some((key, rev)) => newest.get(&key) == Some(&rev),
        })
        .map(|a| a.id)
        .collect();
    assets
        .into_iter()
        .filter(|a| keep.contains(&a.id))
        .collect()
}

/// Format, architecture, version (as `format_version` gives it) and
/// recipe revision of a built package of release `tag`.
pub(crate) type VersionKey = (PackageFormat, String, String, u32);

pub(crate) fn version_key(a: &asset::Model, tag: &str) -> Option<VersionKey> {
    let id = parse_built_id(&a.forge_asset_id)?;
    let format: PackageFormat = a.format.as_deref()?.parse().ok()?;
    Some((
        format,
        id.architecture.to_owned(),
        shelf_core::recipe::format_version(format, tag),
        id.revision,
    ))
}

/// The claim of a version: the release and its built package.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Claim {
    pub release_id: Uuid,
    pub asset_id: Uuid,
    created_at: chrono::DateTime<Utc>,
}

/// The release that first built each version, removed releases included:
/// two tags giving one version (`v1.0` and `1.0`, or `1.0-rc1` and
/// `1.0-RC1` for Alpine) never publish two packages under it. The package
/// is that release's build of the input it holds now, else its newest
/// build of the version (an input uploaded again is built again under it).
pub(crate) fn version_claims(
    tags: &HashMap<Uuid, &str>,
    assets: &[asset::Model],
) -> HashMap<VersionKey, Claim> {
    let keyed: Vec<(VersionKey, &asset::Model)> = assets
        .iter()
        .filter_map(|a| {
            let key = tags
                .get(&a.release_id)
                .and_then(|tag| version_key(a, tag))?;
            Some((key, a))
        })
        .collect();
    let mut claims: HashMap<VersionKey, Claim> = HashMap::new();
    for (key, a) in &keyed {
        let new = Claim {
            release_id: a.release_id,
            asset_id: a.id,
            created_at: a.created_at,
        };
        let claim = claims.entry(key.clone()).or_insert(new);
        if (new.created_at, new.asset_id) < (claim.created_at, claim.asset_id) {
            *claim = new;
        }
    }
    let inputs: HashSet<(Uuid, &str)> = assets
        .iter()
        .filter(|a| a.format.as_deref() == Some(PackageFormat::Raw.as_str()))
        .filter_map(|a| Some((a.release_id, a.sha256.as_deref()?)))
        .collect();
    let current = |a: &asset::Model| {
        parse_built_id(&a.forge_asset_id)
            .is_some_and(|id| inputs.contains(&(a.release_id, id.input)))
    };
    let mut newest: HashMap<&VersionKey, &asset::Model> = HashMap::new();
    for (key, a) in &keyed {
        if claims[key].release_id != a.release_id {
            continue;
        }
        let best = newest.entry(key).or_insert(a);
        if (current(a), a.created_at, a.id) > (current(best), best.created_at, best.id) {
            *best = a;
        }
    }
    for (key, a) in newest {
        if let Some(claim) = claims.get_mut(key) {
            claim.asset_id = a.id;
        }
    }
    claims
}

pub(crate) fn new_asset_row(release_id: Uuid, data: &AssetData) -> asset::ActiveModel {
    asset::ActiveModel {
        id: Set(Uuid::now_v7()),
        release_id: Set(release_id),
        forge_asset_id: Set(data.forge_asset_id.clone()),
        name: Set(data.name.clone()),
        size: Set(to_i64(data.size)),
        sha256: Set(Some(data.sha256.clone())),
        sha256_claimed: Set(data.sha256_claimed),
        download_url: Set(data.download_url.clone()),
        content_type: Set(data.content_type.clone()),
        format: Set(Some(data.format.as_str().to_owned())),
        created_at: Set(Utc::now()),
    }
}

fn asset_matches(row: &asset::Model, data: &AssetData) -> bool {
    row.name == data.name
        && row.size == to_i64(data.size)
        && row.sha256.as_deref() == Some(data.sha256.as_str())
        && row.sha256_claimed == data.sha256_claimed
        && row.download_url == data.download_url
        && row.content_type == data.content_type
        && row.format.as_deref() == Some(data.format.as_str())
}

/// Make the assets of a stored release match `wanted`. Returns whether
/// anything changed.
async fn sync_assets<C: sea_orm::ConnectionTrait>(
    db: &C,
    release_id: Uuid,
    wanted: &[AssetData],
) -> Result<bool> {
    let existing = asset::Entity::find()
        .filter(asset::Column::ReleaseId.eq(release_id))
        .all(db)
        .await
        .map_err(map_db_err)?;
    let mut changed = false;
    // Packages built from a recipe are not the forge's: leave them.
    for row in existing
        .iter()
        .filter(|r| !r.forge_asset_id.starts_with(BUILT_PREFIX))
    {
        match wanted
            .iter()
            .find(|a| a.forge_asset_id == row.forge_asset_id)
        {
            Some(data) if asset_matches(row, data) => {}
            Some(data) => {
                // Re-uploaded under the same id: replace it.
                let mut active: asset::ActiveModel = row.clone().into();
                active.name = Set(data.name.clone());
                active.size = Set(to_i64(data.size));
                active.sha256 = Set(Some(data.sha256.clone()));
                active.sha256_claimed = Set(data.sha256_claimed);
                active.download_url = Set(data.download_url.clone());
                active.content_type = Set(data.content_type.clone());
                active.format = Set(Some(data.format.as_str().to_owned()));
                active.update(db).await.map_err(map_db_err)?;
                changed = true;
            }
            None => {
                asset::Entity::delete_by_id(row.id)
                    .exec(db)
                    .await
                    .map_err(map_db_err)?;
                changed = true;
            }
        }
    }
    for data in wanted {
        if !existing
            .iter()
            .any(|r| r.forge_asset_id == data.forge_asset_id)
        {
            new_asset_row(release_id, data)
                .insert(db)
                .await
                .map_err(map_db_err)?;
            changed = true;
        }
    }
    Ok(changed)
}

pub(crate) fn asset_from_row(row: asset::Model) -> Result<Asset> {
    Ok(Asset {
        id: row.id,
        forge_asset_id: row.forge_asset_id,
        name: row.name,
        size: u64::try_from(row.size)
            .map_err(|_| PersistenceError::Mapping("negative size".into()))?,
        sha256: row
            .sha256
            .ok_or_else(|| PersistenceError::Mapping("asset without sha256".into()))?,
        sha256_claimed: row.sha256_claimed,
        download_url: row.download_url,
        content_type: row.content_type,
        format: parse_enum(
            row.format
                .as_deref()
                .ok_or_else(|| PersistenceError::Mapping("asset without format".into()))?,
        )?,
    })
}

/// (source, SHA-256, format) of the assets with one of `shas` in releases
/// still on the forge, with whether each digest is only claimed.
async fn live_copies<C: sea_orm::ConnectionTrait>(
    db: &C,
    shas: impl Iterator<Item = String>,
) -> Result<HashMap<(Uuid, String, Option<String>), bool>> {
    let shas: Vec<String> = shas.collect::<HashSet<_>>().into_iter().collect();
    let mut live: HashMap<(Uuid, String, Option<String>), bool> = HashMap::new();
    for chunk in shas.chunks(500) {
        let copies: Vec<(Uuid, Option<String>, Option<String>, bool)> = asset::Entity::find()
            .select_only()
            .column(asset::Column::ReleaseId)
            .column(asset::Column::Sha256)
            .column(asset::Column::Format)
            .column(asset::Column::Sha256Claimed)
            .filter(asset::Column::Sha256.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(db)
            .await
            .map_err(map_db_err)?;
        let releases: Vec<Uuid> = copies.iter().map(|c| c.0).collect();
        let mut sources: HashMap<Uuid, Uuid> = HashMap::new();
        for ids in releases.chunks(500) {
            sources.extend(
                release::Entity::find()
                    .select_only()
                    .column(release::Column::Id)
                    .column(release::Column::SourceId)
                    .filter(release::Column::Id.is_in(ids.iter().copied()))
                    .filter(release::Column::RemovedAt.is_null())
                    .into_tuple::<(Uuid, Uuid)>()
                    .all(db)
                    .await
                    .map_err(map_db_err)?,
            );
        }
        for (release, sha, format, claimed) in copies {
            if let (Some(source), Some(sha)) = (sources.get(&release), sha) {
                let only_claimed = live.entry((*source, sha, format)).or_insert(claimed);
                *only_claimed &= claimed;
            }
        }
    }
    Ok(live)
}

async fn sync_releases_in(
    txn: &sea_orm::DatabaseTransaction,
    source_id: Uuid,
    releases: Vec<ReleaseData>,
) -> Result<SyncReport> {
    let existing = release::Entity::find()
        .filter(release::Column::SourceId.eq(source_id))
        .all(txn)
        .await
        .map_err(map_db_err)?;
    let mut report = SyncReport {
        initial: existing.is_empty(),
        ..SyncReport::default()
    };

    for data in &releases {
        match existing
            .iter()
            .find(|r| r.forge_release_id == data.forge_release_id)
        {
            Some(row) => {
                let fields_changed = row.removed_at.is_some()
                    || row.tag != data.tag
                    || row.name != data.name
                    || row.prerelease != data.prerelease
                    // PostgreSQL keeps microseconds: compare at that precision.
                    || row.published_at.timestamp_micros() != data.published_at.timestamp_micros();
                if fields_changed {
                    let mut active: release::ActiveModel = row.clone().into();
                    active.tag = Set(data.tag.clone());
                    active.name = Set(data.name.clone());
                    active.prerelease = Set(data.prerelease);
                    active.published_at = Set(data.published_at);
                    active.removed_at = Set(None);
                    active.update(txn).await.map_err(map_db_err)?;
                }
                let assets_changed = sync_assets(txn, row.id, &data.assets).await?;
                if fields_changed || assets_changed {
                    report.updated += 1;
                }
            }
            None => {
                let id = Uuid::now_v7();
                release::ActiveModel {
                    id: Set(id),
                    source_id: Set(source_id),
                    forge_release_id: Set(data.forge_release_id.clone()),
                    tag: Set(data.tag.clone()),
                    name: Set(data.name.clone()),
                    prerelease: Set(data.prerelease),
                    published_at: Set(data.published_at),
                    created_at: Set(Utc::now()),
                    removed_at: Set(None),
                }
                .insert(txn)
                .await
                .map_err(map_db_err)?;
                for asset in &data.assets {
                    new_asset_row(id, asset)
                        .insert(txn)
                        .await
                        .map_err(map_db_err)?;
                }
                report.added.push(data.tag.clone());
            }
        }
    }

    let gone: Vec<&release::Model> = existing
        .iter()
        .filter(|r| r.removed_at.is_none())
        .filter(|r| {
            !releases
                .iter()
                .any(|d| d.forge_release_id == r.forge_release_id)
        })
        .collect();
    if !gone.is_empty() {
        report.removed = gone.len();
        // Kept, hidden, with their assets: a kept snapshot or environment
        // version may still list them. The janitor deletes them after.
        release::Entity::update_many()
            .col_expr(release::Column::RemovedAt, Expr::value(Utc::now()))
            .filter(release::Column::Id.is_in(gone.iter().map(|r| r.id)))
            .exec(txn)
            .await
            .map_err(map_db_err)?;
    }

    Ok(report)
}

impl SeaOrmRepository {
    async fn asset_by_sha256(
        &self,
        format: PackageFormat,
        sha256: &str,
        sources: &[Uuid],
        current: bool,
    ) -> Result<Option<(Asset, Uuid)>> {
        // A digest the forge computed first: a release claiming another
        // source's digest is never fetched in its place.
        let rows = asset::Entity::find()
            .filter(asset::Column::Format.eq(format.as_str()))
            .filter(asset::Column::Sha256.eq(sha256))
            .order_by_asc(asset::Column::Sha256Claimed)
            .order_by_asc(asset::Column::CreatedAt)
            .all(&self.conn)
            .await
            .map_err(map_db_err)?;
        if rows.is_empty() || sources.is_empty() {
            return Ok(None);
        }
        let release_ids: Vec<Uuid> = rows.iter().map(|r| r.release_id).collect();
        let mut owners = release::Entity::find()
            .filter(release::Column::Id.is_in(release_ids))
            .filter(release::Column::SourceId.is_in(sources.iter().copied()));
        if current {
            owners = owners.filter(not_moved());
        }
        let owners: HashMap<Uuid, (Uuid, bool)> = owners
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| (r.id, (r.source_id, r.removed_at.is_some())))
            .collect();
        // A digest the forge computed first, then a release still on the
        // forge (one gone from its list may have a dead address, or only
        // have fallen out of the list), then the oldest.
        let mut found: Vec<(bool, Uuid, asset::Model)> = rows
            .into_iter()
            .filter_map(|row| {
                owners
                    .get(&row.release_id)
                    .map(|&(source, removed)| (removed, source, row))
            })
            .collect();
        found.sort_by_key(|(removed, _, row)| (row.sha256_claimed, *removed));
        found
            .into_iter()
            .next()
            .map(|(_, source, row)| asset_from_row(row).map(|a| (a, source)))
            .transpose()
    }
}

#[async_trait]
impl ReleaseRepository for SeaOrmRepository {
    async fn sync_releases(
        &self,
        source_id: Uuid,
        releases: Vec<ReleaseData>,
    ) -> Result<SyncReport> {
        let txn = self.begin_write().await?;
        let report = sync_releases_in(&txn, source_id, releases).await?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(report)
    }

    async fn sync_polled_releases(
        &self,
        source: &Source,
        releases: Vec<ReleaseData>,
    ) -> Result<Option<SyncReport>> {
        let txn = self.begin_write().await?;
        if !lock_if_watching(&txn, source).await? {
            return Ok(None);
        }
        let report = sync_releases_in(&txn, source.id, releases).await?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(Some(report))
    }

    async fn find_asset_by_sha256(
        &self,
        format: PackageFormat,
        sha256: &str,
        sources: &[Uuid],
    ) -> Result<Option<(Asset, Uuid)>> {
        self.asset_by_sha256(format, sha256, sources, false).await
    }

    async fn find_current_asset_by_sha256(
        &self,
        format: PackageFormat,
        sha256: &str,
        sources: &[Uuid],
    ) -> Result<Option<(Asset, Uuid)>> {
        self.asset_by_sha256(format, sha256, sources, true).await
    }

    async fn asset_origins(
        &self,
        sha256s: &[String],
    ) -> Result<Vec<shelf_core::release::AssetOrigin>> {
        let mut origins = Vec::new();
        for chunk in sha256s.chunks(500) {
            let assets: Vec<(Option<String>, String, Uuid)> = asset::Entity::find()
                .select_only()
                .column(asset::Column::Sha256)
                .column(asset::Column::Name)
                .column(asset::Column::ReleaseId)
                .filter(asset::Column::Sha256.is_in(chunk.iter().cloned()))
                .order_by_asc(asset::Column::CreatedAt)
                .into_tuple()
                .all(&self.conn)
                .await
                .map_err(map_db_err)?;
            let release_ids: Vec<Uuid> = assets.iter().map(|a| a.2).collect();
            let sources: HashMap<Uuid, (Uuid, bool)> = release::Entity::find()
                .select_only()
                .column(release::Column::Id)
                .column(release::Column::SourceId)
                .column(release::Column::RemovedAt)
                .filter(release::Column::Id.is_in(release_ids))
                .into_tuple::<(Uuid, Uuid, Option<chrono::DateTime<Utc>>)>()
                .all(&self.conn)
                .await
                .map_err(map_db_err)?
                .into_iter()
                .map(|(id, source, removed)| (id, (source, removed.is_some())))
                .collect();
            // Removed releases first, then live ones, oldest first in each.
            let mut assets: Vec<_> = assets
                .into_iter()
                .filter_map(|(sha, name, release)| {
                    let &(source, removed) = sources.get(&release)?;
                    Some((removed, sha, name, source))
                })
                .collect();
            assets.sort_by_key(|a| !a.0);
            for (_, sha, name, source_id) in assets {
                if let Some(sha) = sha {
                    origins.push(shelf_core::release::AssetOrigin {
                        sha256: sha,
                        name,
                        source_id,
                    });
                }
            }
        }
        Ok(origins)
    }

    async fn prune_removed_assets(
        &self,
        listed: &HashSet<String>,
        removed_before: chrono::DateTime<Utc>,
    ) -> Result<u64> {
        use sea_orm::QueryTrait;
        let txn = self.begin_write_read_committed().await?;
        crate::snapshots::lock_blobs(&txn, true).await?;
        let gone_releases = || {
            release::Entity::find()
                .filter(release::Column::RemovedAt.is_not_null())
                .filter(release::Column::RemovedAt.lt(removed_before))
        };
        let mut query = gone_releases()
            .select_only()
            .column(release::Column::Id)
            .column(release::Column::SourceId);
        // A release back on the forge meanwhile waits for its sync to
        // commit, and is then left out.
        if sea_orm::ConnectionTrait::get_database_backend(&txn) == sea_orm::DbBackend::Postgres {
            query = query.lock_exclusive();
        }
        let removed: HashMap<Uuid, Uuid> = query
            .into_tuple()
            .all(&txn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .collect();
        let removed_ids: Vec<Uuid> = removed.keys().copied().collect();
        let mut deleted = 0;
        for ids in removed_ids.chunks(500) {
            #[allow(clippy::type_complexity)]
            let rows: Vec<(Uuid, Uuid, String, Option<String>, Option<String>, bool)> =
                asset::Entity::find()
                    .select_only()
                    .column(asset::Column::Id)
                    .column(asset::Column::ReleaseId)
                    .column(asset::Column::ForgeAssetId)
                    .column(asset::Column::Sha256)
                    .column(asset::Column::Format)
                    .column(asset::Column::Sha256Claimed)
                    .filter(asset::Column::ReleaseId.is_in(ids.iter().copied()))
                    .into_tuple()
                    .all(&txn)
                    .await
                    .map_err(map_db_err)?;
            let live = live_copies(&txn, rows.iter().filter_map(|r| r.3.clone())).await?;
            let gone: Vec<Uuid> = rows
                .iter()
                .filter(|(_, release, forge_id, sha, format, claimed)| {
                    // A live release of the source with the file in the same
                    // format serves it, unless its digest is only claimed
                    // where this one's is the forge's.
                    let duplicate = sha.as_ref().is_some_and(|s| {
                        live.get(&(removed[release], s.clone(), format.clone()))
                            .is_some_and(|&only_claimed| !only_claimed || *claimed)
                    });
                    !forge_id.starts_with(BUILT_PREFIX)
                        && (duplicate || !sha.as_ref().is_some_and(|s| listed.contains(s)))
                })
                .map(|(id, ..)| *id)
                .collect();
            let holding: HashSet<Uuid> = {
                let gone: HashSet<&Uuid> = gone.iter().collect();
                rows.iter()
                    .filter(|(id, ..)| !gone.contains(id))
                    .map(|(_, release, ..)| *release)
                    .collect()
            };
            for chunk in gone.chunks(500) {
                deleted += asset::Entity::delete_many()
                    .filter(asset::Column::Id.is_in(chunk.iter().copied()))
                    .filter(
                        asset::Column::ReleaseId.in_subquery(
                            gone_releases()
                                .select_only()
                                .column(release::Column::Id)
                                .into_query(),
                        ),
                    )
                    .exec(&txn)
                    .await
                    .map_err(map_db_err)?
                    .rows_affected;
            }
            let empty: Vec<Uuid> = ids
                .iter()
                .copied()
                .filter(|id| !holding.contains(id))
                .collect();
            if !empty.is_empty() {
                release::Entity::delete_many()
                    .filter(release::Column::Id.is_in(empty))
                    .filter(release::Column::RemovedAt.is_not_null())
                    .filter(release::Column::RemovedAt.lt(removed_before))
                    .exec(&txn)
                    .await
                    .map_err(map_db_err)?;
            }
        }
        txn.commit().await.map_err(map_db_err)?;
        Ok(deleted)
    }

    async fn list_releases(&self, source_id: Uuid) -> Result<Vec<Release>> {
        // A move's leftovers claim no version: their built packages never
        // move to a release of the new repository.
        let all = release::Entity::find()
            .filter(release::Column::SourceId.eq(source_id))
            .filter(not_moved())
            .order_by_desc(release::Column::PublishedAt)
            .all(&self.conn)
            .await
            .map_err(map_db_err)?;
        let ids: Vec<Uuid> = all.iter().map(|r| r.id).collect();
        let current = recipe::Entity::find_by_id(source_id)
            .filter(recipe::Column::DeletedAt.is_null())
            .one(&self.conn)
            .await
            .map_err(map_db_err)?
            .and_then(|r| {
                let recipe: shelf_core::recipe::Recipe = serde_json::from_value(r.recipe).ok()?;
                // One breaking a rule set since it was stored publishes
                // nothing; the builder matches with the stored one.
                recipe.clone().validated().ok()?;
                Some((
                    u32::try_from(r.revision).ok()?,
                    u32::try_from(r.published_from).ok()?,
                    recipe.matcher(),
                ))
            });
        let assets: Vec<asset::Model> = asset::Entity::find()
            .filter(asset::Column::ReleaseId.is_in(ids))
            .order_by_asc(asset::Column::Name)
            .all(&self.conn)
            .await
            .map_err(map_db_err)?;
        let tags: HashMap<Uuid, &str> = all.iter().map(|r| (r.id, r.tag.as_str())).collect();
        let claims = version_claims(&tags, &assets);
        let range = current
            .as_ref()
            .map(|(revision, floor, _)| (*floor, *revision));
        let claimed: HashSet<Uuid> = claims.values().map(|c| c.asset_id).collect();
        let mut built_rows: HashMap<Uuid, asset::Model> = assets
            .iter()
            .filter(|a| claimed.contains(&a.id))
            .map(|a| (a.id, a.clone()))
            .collect();
        let prerelease: HashMap<Uuid, bool> = all.iter().map(|r| (r.id, r.prerelease)).collect();
        let live: HashSet<Uuid> = all
            .iter()
            .filter(|r| r.removed_at.is_none())
            .map(|r| r.id)
            .collect();
        let mut assets = published_built(
            assets
                .into_iter()
                .filter(|a| live.contains(&a.release_id))
                .collect(),
            current,
        );
        let rows: Vec<release::Model> = all
            .iter()
            .filter(|r| r.removed_at.is_none())
            .cloned()
            .collect();

        let mut releases: Vec<Release> = rows
            .into_iter()
            .map(|row| {
                let (mut mine, rest): (Vec<_>, Vec<_>) =
                    assets.drain(..).partition(|a| a.release_id == row.id);
                assets = rest;
                mine.retain(|a| match version_key(a, &row.tag) {
                    Some(key) => claims.get(&key).map(|c| c.release_id) == Some(row.id),
                    None => true,
                });
                Ok(Release {
                    id: row.id,
                    source_id: row.source_id,
                    forge_release_id: row.forge_release_id,
                    tag: row.tag,
                    name: row.name,
                    prerelease: row.prerelease,
                    published_at: row.published_at,
                    assets: mine
                        .into_iter()
                        .map(asset_from_row)
                        .collect::<Result<_>>()?,
                })
            })
            .collect::<Result<_>>()?;

        // A version whose release is gone from the forge, or past the kept
        // releases, stays published: its package moves to the newest kept
        // release giving the same version (a release deleted and published
        // again under its tag, say).
        let Some((floor, revision)) = range else {
            return Ok(releases);
        };
        let in_range = |rev: &u32| (floor..=revision).contains(rev);
        if !claims.keys().any(|(_, _, _, rev)| in_range(rev)) {
            return Ok(releases);
        }
        let Some(source) = self.find_source(source_id).await? else {
            return Ok(releases);
        };
        let kept: HashSet<Uuid> =
            shelf_core::shelf::kept_releases(&source, &releases, source.rules.include_prereleases)
                .map(|r| r.id)
                .collect();
        let mut orphans: Vec<(&VersionKey, &Claim)> = claims
            .iter()
            .filter(|((_, _, _, rev), c)| in_range(rev) && !kept.contains(&c.release_id))
            .collect();
        // The newest revision of a version first; an older one never goes
        // where a kept release of its channel already has that version at
        // least as new.
        orphans.sort_by(|a, b| {
            b.0.3
                .cmp(&a.0.3)
                .then_with(|| a.1.asset_id.cmp(&b.1.asset_id))
        });
        for ((format, arch, version, rev), claim) in orphans {
            let same = |a: &Asset| {
                a.format == *format
                    && a.built_from()
                        .is_some_and(|b| b.architecture == arch.as_str())
            };
            let current = |r: &Release| {
                r.assets
                    .iter()
                    .any(|a| same(a) && a.built_from().is_some_and(|b| b.revision >= *rev))
            };
            let gives = |r: &Release| {
                kept.contains(&r.id)
                    && shelf_core::recipe::format_version(*format, &r.tag) == *version
            };
            // A stable version stays in the stable channel when it can.
            let stable = !prerelease.get(&claim.release_id).copied().unwrap_or(false);
            if releases
                .iter()
                .any(|r| gives(r) && current(r) && (!stable || !r.prerelease))
            {
                continue;
            }
            let candidates: Vec<usize> = (0..releases.len())
                .filter(|&i| gives(&releases[i]))
                .collect();
            let Some(target) = candidates
                .iter()
                .copied()
                .find(|&i| stable && !releases[i].prerelease)
                .or_else(|| candidates.first().copied())
            else {
                continue;
            };
            let Some(row) = built_rows.remove(&claim.asset_id) else {
                continue;
            };
            for r in &mut releases {
                r.assets.retain(|a| a.id != claim.asset_id);
            }
            // An older revision of the target gives way.
            releases[target].assets.retain(|a| !same(a));
            releases[target].assets.push(asset_from_row(row)?);
        }
        Ok(releases)
    }
}

fn payload_to_json(payload: &EventPayload) -> Value {
    match payload {
        EventPayload::ReleasePublished(r) => json!({
            "owner": r.owner,
            "repo": r.repo,
            "tag": r.tag,
            "name": r.name,
            "prerelease": r.prerelease,
            "publishedAt": r.published_at,
            "packages": r.packages,
            "url": r.url,
        }),
    }
}

fn payload_from_json(kind: &str, value: &Value) -> Result<EventPayload> {
    let bad = |what: &str| PersistenceError::Mapping(format!("event payload: {what}"));
    let text = |key: &str| {
        value[key]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| bad(key))
    };
    match kind {
        "release_published" => Ok(EventPayload::ReleasePublished(ReleasePublished {
            owner: text("owner")?,
            repo: text("repo")?,
            tag: text("tag")?,
            name: value["name"].as_str().map(str::to_owned),
            prerelease: value["prerelease"]
                .as_bool()
                .ok_or_else(|| bad("prerelease"))?,
            published_at: text("publishedAt")?
                .parse()
                .map_err(|_| bad("publishedAt"))?,
            packages: value["packages"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| bad("packages"))?,
            url: value["url"].as_str().map(str::to_owned),
        })),
        other => Err(PersistenceError::Mapping(format!(
            "unknown event kind {other:?}"
        ))),
    }
}

fn event_from_row(row: event::Model) -> Result<Event> {
    Ok(Event {
        id: row.id,
        source_id: row.source_id,
        payload: payload_from_json(&row.kind, &row.payload)?,
        created_at: row.created_at,
    })
}

async fn insert_events<C: sea_orm::ConnectionTrait>(
    conn: &C,
    events: Vec<NewEvent>,
) -> Result<Vec<Event>> {
    let mut stored = Vec::with_capacity(events.len());
    for new in events {
        let row = event::ActiveModel {
            id: Set(Uuid::now_v7()),
            kind: Set(new.payload.kind().to_owned()),
            source_id: Set(new.source_id),
            payload: Set(payload_to_json(&new.payload)),
            created_at: Set(Utc::now()),
        }
        .insert(conn)
        .await
        .map_err(map_db_err)?;
        stored.push(event_from_row(row)?);
    }
    Ok(stored)
}

#[async_trait]
impl EventRepository for SeaOrmRepository {
    async fn record_events(&self, events: Vec<NewEvent>) -> Result<Vec<Event>> {
        insert_events(&self.conn, events).await
    }

    async fn record_polled_events(
        &self,
        source: &Source,
        events: Vec<NewEvent>,
    ) -> Result<Vec<Event>> {
        let txn = self.begin_write().await?;
        if !lock_if_watching(&txn, source).await? {
            return Ok(Vec::new());
        }
        let stored = insert_events(&txn, events).await?;
        txn.commit().await.map_err(map_db_err)?;
        Ok(stored)
    }

    async fn count_events_since(
        &self,
        kind: &str,
        since: chrono::DateTime<Utc>,
        sources: Option<&[Uuid]>,
    ) -> Result<u64> {
        let mut query = event::Entity::find()
            .filter(event::Column::Kind.eq(kind))
            .filter(event::Column::CreatedAt.gte(since));
        if let Some(sources) = sources {
            query = query.filter(event::Column::SourceId.is_in(sources.iter().copied()));
        }
        query.count(&self.conn).await.map_err(map_db_err)
    }

    async fn prune_events(&self, before: chrono::DateTime<Utc>) -> Result<u64> {
        Ok(event::Entity::delete_many()
            .filter(event::Column::CreatedAt.lt(before))
            .exec(&self.conn)
            .await
            .map_err(map_db_err)?
            .rows_affected)
    }

    async fn list_events(&self, limit: u64, sources: Option<&[Uuid]>) -> Result<Vec<Event>> {
        let mut query = event::Entity::find();
        if let Some(sources) = sources {
            query = query.filter(event::Column::SourceId.is_in(sources.iter().copied()));
        }
        query
            .order_by_desc(event::Column::CreatedAt)
            .order_by_desc(event::Column::Id)
            .limit(limit)
            .all(&self.conn)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(event_from_row)
            .collect()
    }
}
