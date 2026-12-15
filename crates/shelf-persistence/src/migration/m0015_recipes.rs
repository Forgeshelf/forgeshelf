//! Recipes: how to build a native package from the bare binary a source
//! releases. One per source; packages built from it are rows of `assets`.
//!
//! A release gone from the forge list is deleted with its assets, unless it
//! holds built packages: those are kept until no snapshot lists them, so the
//! release stays, marked `removed_at`.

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
                    .table("recipes")
                    .col(uuid("source_id").primary_key())
                    .col(json_binary("recipe"))
                    // Raised on every change: built packages carry it.
                    .col(integer("revision"))
                    .col(timestamp_with_time_zone("updated_at"))
                    // A removed recipe stays, marked: its revision goes on
                    // if it is set again, so no version is built twice.
                    .col(timestamp_with_time_zone_null("deleted_at"))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_recipes_source")
                            .from("recipes", "source_id")
                            .to("sources", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table("releases")
                    .add_column(timestamp_with_time_zone_null("removed_at"))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("releases")
                    .drop_column("removed_at")
                    .to_owned(),
            )
            .await?;
        manager
            .drop_table(Table::drop().table("recipes").to_owned())
            .await
    }
}
