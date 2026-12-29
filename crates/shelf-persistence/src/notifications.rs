//! `NotificationRepository`: notification channels.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
};
use shelf_core::notify::{ChannelInput, NotificationChannel};
use shelf_core::repository::{NotificationRepository, PersistenceError, Result};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::map_db_err;
use crate::entity::notification_channel;

fn from_row(row: notification_channel::Model) -> Result<NotificationChannel> {
    let bad =
        |e: serde_json::Error| PersistenceError::Mapping(format!("notification channel: {e}"));
    Ok(NotificationChannel {
        id: row.id,
        input: ChannelInput {
            name: row.name,
            target: serde_json::from_value(row.target).map_err(bad)?,
            enabled: row.enabled,
            include_prereleases: row.include_prereleases,
            source_ids: serde_json::from_value(row.source_ids).map_err(bad)?,
        },
        created_at: row.created_at,
        last_sent_at: row.last_sent_at,
        last_error: row.last_error,
    })
}

fn apply(model: &mut notification_channel::ActiveModel, input: ChannelInput) {
    model.name = Set(input.name);
    model.target = Set(serde_json::to_value(&input.target).expect("target serializes"));
    model.enabled = Set(input.enabled);
    model.include_prereleases = Set(input.include_prereleases);
    model.source_ids = Set(serde_json::to_value(&input.source_ids).expect("ids serialize"));
}

impl SeaOrmRepository {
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
            .map(from_row)
            .collect()
    }

    async fn find_channel(&self, id: Uuid) -> Result<Option<NotificationChannel>> {
        match self.channel_row(id).await {
            Ok(row) => from_row(row).map(Some),
            Err(PersistenceError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn create_channel(&self, input: ChannelInput) -> Result<NotificationChannel> {
        let mut model = notification_channel::ActiveModel {
            id: Set(Uuid::now_v7()),
            created_at: Set(Utc::now()),
            last_sent_at: Set(None),
            last_error: Set(None),
            ..Default::default()
        };
        apply(&mut model, input);
        from_row(model.insert(self.connection()).await.map_err(map_db_err)?)
    }

    async fn update_channel(&self, id: Uuid, input: ChannelInput) -> Result<NotificationChannel> {
        let mut model = self.channel_row(id).await?.into_active_model();
        apply(&mut model, input);
        from_row(model.update(self.connection()).await.map_err(map_db_err)?)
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
