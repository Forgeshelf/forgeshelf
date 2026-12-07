//! Environments of a shelf (`prod`, `staging`…) and their promotions.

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
                    .table("environments")
                    .col(pk_uuid("id"))
                    .col(uuid("shelf_id"))
                    .col(string("name"))
                    .col(string("channel"))
                    .col(timestamp_with_time_zone("created_at"))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_environments_shelf")
                            .from("environments", "shelf_id")
                            .to("shelves", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("ux_environments_shelf_name")
                    .table("environments")
                    .col("shelf_id")
                    .col("name")
                    .unique()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table("environment_versions")
                    .col(pk_uuid("id"))
                    .col(uuid("environment_id"))
                    // {"snapshot": {"id", "publishedAt"}} or {"rollback": {"versionId"}},
                    // then "packages" and "files" (path -> blob SHA-256).
                    .col(json_binary("manifest"))
                    .col(timestamp_with_time_zone("promoted_at"))
                    .col(uuid_null("promoted_by"))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_environment_versions_environment")
                            .from("environment_versions", "environment_id")
                            .to("environments", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("ix_environment_versions_environment")
                    .table("environment_versions")
                    .col("environment_id")
                    .col("promoted_at")
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("environment_versions").to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table("environments").to_owned())
            .await
    }
}
