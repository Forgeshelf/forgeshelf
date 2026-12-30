//! `NotificationRepository`: notification channels.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, EntityTrait, IntoActiveModel, QueryFilter,
    QueryOrder, QuerySelect,
};
use serde_json::{Value, json};
use shelf_core::notify::{ChannelInput, NotificationChannel, NotifyTarget};
use shelf_core::repository::{NotificationRepository, PersistenceError, Result};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::map_db_err;
use crate::entity::notification_channel;
use crate::secrets::Keyring;

/// What the startup pass did to the stored channels.
#[derive(Debug, Default)]
pub struct ChannelSealing {
    /// Encrypted with the current key now: stored in clear, or with an
    /// earlier key.
    pub sealed: usize,
    /// Webhook and ntfy channels left in clear: no key is configured.
    pub in_clear: usize,
    pub unreadable: Vec<UnreadableChannel>,
}

/// A channel none of the configured keys decrypts.
#[derive(Debug)]
pub struct UnreadableChannel {
    pub id: Uuid,
    pub name: String,
    pub reason: String,
}

/// Binds a sealed target to its row: it cannot be moved to another.
fn aad(id: Uuid, kind: &str) -> Vec<u8> {
    format!("forgeshelf:notification_channels.target:{id}:{kind}").into_bytes()
}

fn static_kind(kind: &str) -> &'static str {
    match kind {
        "webhook" => "webhook",
        "ntfy" => "ntfy",
        "email" => "email",
        _ => "unknown",
    }
}

fn sealed_part(stored: &Value) -> Option<(&str, &'static str)> {
    let sealed = stored.get("sealed")?.as_str()?;
    let kind = static_kind(stored.get("kind").and_then(Value::as_str).unwrap_or(""));
    Some((sealed, kind))
}

fn store_target(keyring: Option<&Keyring>, id: Uuid, target: &NotifyTarget) -> Result<Value> {
    let plain = serde_json::to_value(target)
        .map_err(|e| PersistenceError::Mapping(format!("notification channel: {e}")))?;
    let Some(keyring) = keyring else {
        return Ok(plain);
    };
    let kind = target.kind();
    Ok(json!({
        "kind": kind,
        "sealed": keyring.seal(plain.to_string().as_bytes(), &aad(id, kind)),
    }))
}

fn read_target(keyring: Option<&Keyring>, id: Uuid, stored: Value) -> Result<NotifyTarget> {
    let bad =
        |e: serde_json::Error| PersistenceError::Mapping(format!("notification channel: {e}"));
    let Some((sealed, kind)) = sealed_part(&stored).map(|(s, k)| (s.to_owned(), k)) else {
        return serde_json::from_value(stored).map_err(bad);
    };
    let unreadable = |reason: String| NotifyTarget::Unreadable {
        kind: kind.to_owned(),
        reason,
    };
    let Some(keyring) = keyring else {
        return Ok(unreadable(
            "its settings are encrypted, and FORGESHELF_SECRETS_KEY is not set".into(),
        ));
    };
    match keyring.open(&sealed, &aad(id, kind)) {
        Ok(plain) => {
            let target: NotifyTarget = serde_json::from_slice(&plain).map_err(|_| {
                PersistenceError::Mapping(format!(
                    "notification channel {id}: decrypted settings are not valid"
                ))
            })?;
            if target.kind() != kind {
                return Err(PersistenceError::Mapping(format!(
                    "notification channel {id}: sealed {} target stored as {kind}",
                    target.kind()
                )));
            }
            Ok(target)
        }
        Err(e) => Ok(unreadable(format!("its settings do not decrypt: {e}"))),
    }
}

impl SeaOrmRepository {
    fn channel(&self, row: notification_channel::Model) -> Result<NotificationChannel> {
        let bad =
            |e: serde_json::Error| PersistenceError::Mapping(format!("notification channel: {e}"));
        Ok(NotificationChannel {
            id: row.id,
            input: ChannelInput {
                name: row.name,
                target: read_target(self.keyring(), row.id, row.target)?,
                enabled: row.enabled,
                include_prereleases: row.include_prereleases,
                source_ids: serde_json::from_value(row.source_ids).map_err(bad)?,
            },
            created_at: row.created_at,
            last_sent_at: row.last_sent_at,
            last_error: row.last_error,
        })
    }

    fn apply(
        &self,
        model: &mut notification_channel::ActiveModel,
        id: Uuid,
        input: ChannelInput,
    ) -> Result<()> {
        model.target = Set(store_target(self.keyring(), id, &input.target)?);
        model.name = Set(input.name);
        model.enabled = Set(input.enabled);
        model.include_prereleases = Set(input.include_prereleases);
        model.source_ids = Set(serde_json::to_value(&input.source_ids).expect("ids serialize"));
        Ok(())
    }

    /// Encrypts with the current key the channels stored in clear or with
    /// an earlier key, and reports those that cannot be decrypted. Without
    /// a key, changes nothing.
    pub async fn seal_channels(&self) -> Result<ChannelSealing> {
        let txn = self.begin_write().await?;
        let rows = notification_channel::Entity::find()
            .order_by_asc(notification_channel::Column::Name)
            .order_by_asc(notification_channel::Column::Id)
            .lock_exclusive()
            .all(&txn)
            .await
            .map_err(map_db_err)?;
        let mut report = ChannelSealing::default();
        for row in rows {
            let stale = match (sealed_part(&row.target), self.keyring()) {
                (Some((sealed, _)), Some(keyring)) => keyring.is_stale(sealed),
                (Some(_), None) => false,
                (None, Some(_)) => true,
                (None, None) => {
                    if matches!(
                        row.target.get("kind").and_then(Value::as_str),
                        Some("webhook" | "ntfy")
                    ) {
                        report.in_clear += 1;
                    }
                    false
                }
            };
            let target = match read_target(self.keyring(), row.id, row.target.clone()) {
                Ok(NotifyTarget::Unreadable { reason, .. }) => {
                    report.unreadable.push(UnreadableChannel {
                        id: row.id,
                        name: row.name,
                        reason,
                    });
                    continue;
                }
                Ok(target) => target,
                Err(e) => {
                    log::warn!("notification channel {}: {e}", row.id);
                    continue;
                }
            };
            if !stale {
                continue;
            }
            let id = row.id;
            let mut model = row.into_active_model();
            model.target = Set(store_target(self.keyring(), id, &target)?);
            model.update(&txn).await.map_err(map_db_err)?;
            report.sealed += 1;
        }
        txn.commit().await.map_err(map_db_err)?;
        Ok(report)
    }

    async fn channel_row(&self, id: Uuid) -> Result<notification_channel::Model> {
        notification_channel::Entity::find_by_id(id)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)
    }
}

#[async_trait]
impl NotificationRepository for SeaOrmRepository {
    async fn list_channels(&self) -> Result<Vec<NotificationChannel>> {
        notification_channel::Entity::find()
            .order_by_asc(notification_channel::Column::Name)
            .order_by_asc(notification_channel::Column::Id)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|row| self.channel(row))
            .collect()
    }

    async fn find_channel(&self, id: Uuid) -> Result<Option<NotificationChannel>> {
        match self.channel_row(id).await {
            Ok(row) => self.channel(row).map(Some),
            Err(PersistenceError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn create_channel(&self, input: ChannelInput) -> Result<NotificationChannel> {
        let id = Uuid::now_v7();
        let mut model = notification_channel::ActiveModel {
            id: Set(id),
            created_at: Set(Utc::now()),
            last_sent_at: Set(None),
            last_error: Set(None),
            ..Default::default()
        };
        self.apply(&mut model, id, input)?;
        self.channel(model.insert(self.connection()).await.map_err(map_db_err)?)
    }

    async fn update_channel(&self, id: Uuid, input: ChannelInput) -> Result<NotificationChannel> {
        let mut model = self.channel_row(id).await?.into_active_model();
        self.apply(&mut model, id, input)?;
        self.channel(model.update(self.connection()).await.map_err(map_db_err)?)
    }

    async fn delete_channel(&self, id: Uuid) -> Result<()> {
        let done = notification_channel::Entity::delete_by_id(id)
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        if done.rows_affected == 0 {
            return Err(PersistenceError::NotFound);
        }
        Ok(())
    }

    async fn record_delivery(
        &self,
        id: Uuid,
        at: DateTime<Utc>,
        error: Option<String>,
    ) -> Result<()> {
        let updated = notification_channel::Entity::update_many()
            .col_expr(
                notification_channel::Column::LastSentAt,
                Expr::value(Some(at)),
            )
            .col_expr(notification_channel::Column::LastError, Expr::value(error))
            .filter(notification_channel::Column::Id.eq(id))
            .filter(
                Condition::any()
                    .add(notification_channel::Column::LastSentAt.is_null())
                    .add(notification_channel::Column::LastSentAt.lte(at)),
            )
            .exec(self.connection())
            .await
            .map_err(map_db_err)?;
        if updated.rows_affected == 0 {
            // Gone, or a later outcome is there already.
            self.channel_row(id).await?;
        }
        Ok(())
    }
}
