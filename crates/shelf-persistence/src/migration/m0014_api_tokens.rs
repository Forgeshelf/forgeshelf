//! API tokens: credentials of automation for `/api/v1`, each with a scope.
//! The scope lives in its own table, one grant per row, as `grants` does.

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
                    .table("api_tokens")
                    .col(pk_uuid("id"))
                    .col(string("name"))
                    // SHA-256 of the secret; the secret itself is shown once.
                    .col(string_uniq("token_hash"))
                    .col(uuid("created_by"))
                    .col(timestamp_with_time_zone("created_at"))
                    .col(timestamp_with_time_zone_null("last_used_at"))
                    .col(timestamp_with_time_zone_null("expires_at"))
                    .col(timestamp_with_time_zone_null("revoked_at"))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_api_tokens_created_by")
                            .from("api_tokens", "created_by")
                            .to("users", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table("api_token_scopes")
                    .col(pk_uuid("id"))
                    .col(uuid("api_token_id"))
                    // Object kind and id (nil for the instance), level.
                    .col(string("object_kind"))
                    .col(uuid("object_id"))
                    .col(string("level"))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_api_token_scopes_token")
                            .from("api_token_scopes", "api_token_id")
                            .to("api_tokens", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("ix_api_token_scopes_token")
                    .table("api_token_scopes")
                    .col("api_token_id")
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("api_token_scopes").to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table("api_tokens").to_owned())
            .await
    }
}
