//! Notification channels: webhooks, ntfy topics and email recipients that
//! announce new releases.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table("notification_channels")
                    .col(pk_uuid("id"))
                    .col(string("name"))
                    // `NotifyTarget` as JSON: kind and its settings.
                    .col(json_binary("target"))
                    .col(boolean("enabled"))
                    .col(boolean("include_prereleases"))
                    // Source ids; empty: every source.
                    .col(json_binary("source_ids"))
                    .col(timestamp_with_time_zone("created_at"))
                    .col(timestamp_with_time_zone_null("last_sent_at"))
                    .col(text_null("last_error"))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("notification_channels").to_owned())
            .await
    }
}
