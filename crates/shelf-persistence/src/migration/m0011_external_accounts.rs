//! Accounts from an identity provider: `users.provider` and `external_id`
//! (the provider's stable subject), unique together; such accounts have no
//! password (an empty hash, which no password matches). `grants.origin`:
//! `local` for grants given by hand, else the provider that gave them.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for column in ["provider", "external_id"] {
            manager
                .alter_table(
                    Table::alter()
                        .table("users")
                        .add_column(string_null(column))
                        .to_owned(),
                )
                .await?;
        }
        manager
            .create_index(
                Index::create()
                    .name("ux_users_external")
                    .table("users")
                    .col("provider")
                    .col("external_id")
                    .unique()
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table("grants")
                    .add_column(string("origin").default("local"))
                    .to_owned(),
            )
            .await?;
        // One grant per object and origin: a provider's grant and one given
        // by hand may name the same object.
        manager
            .drop_index(
                Index::drop()
                    .name("uq_grants_subject_object")
                    .table("grants")
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uq_grants_subject_object_origin")
                    .table("grants")
                    .col("subject_kind")
                    .col("subject_id")
                    .col("object_kind")
                    .col("object_id")
                    .col("origin")
                    .unique()
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .name("uq_grants_subject_object_origin")
                    .table("grants")
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uq_grants_subject_object")
                    .table("grants")
                    .col("subject_kind")
                    .col("subject_id")
                    .col("object_kind")
                    .col("object_id")
                    .unique()
                    .to_owned(),
            )
            .await?;
        manager
            .drop_index(
                Index::drop()
                    .name("ux_users_external")
                    .table("users")
                    .to_owned(),
            )
            .await?;
        for column in ["provider", "external_id"] {
            manager
                .alter_table(Table::alter().table("users").drop_column(column).to_owned())
                .await?;
        }
        manager
            .alter_table(
                Table::alter()
                    .table("grants")
                    .drop_column("origin")
                    .to_owned(),
            )
            .await
    }
}
