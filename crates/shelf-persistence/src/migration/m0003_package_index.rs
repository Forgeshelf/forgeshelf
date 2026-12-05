//! `package_meta` becomes the indexing record of a header: parsed (with a
//! summary for listings) or failed (with the error and the retry time).
//! The table was never written before this migration: it is recreated.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("package_meta").to_owned())
            .await?;
        manager
            .create_table(
                Table::create()
                    .table("package_meta")
                    .col(string("format"))
                    .col(integer("parser_version"))
                    .col(string("sha256"))
                    // `indexed` or `failed`.
                    .col(string("status"))
                    .col(string_null("package_name"))
                    .col(string_null("package_version"))
                    .col(string_null("package_arch"))
                    .col(json_binary_null("data"))
                    .col(text_null("error"))
                    .col(integer("attempts").default(0))
                    .col(timestamp_with_time_zone_null("retry_at"))
                    .col(timestamp_with_time_zone("updated_at"))
                    .primary_key(
                        Index::create()
                            .col("format")
                            .col("parser_version")
                            .col("sha256"),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("package_meta").to_owned())
            .await?;
        manager
            .create_table(
                Table::create()
                    .table("package_meta")
                    .col(string("format"))
                    .col(integer("parser_version"))
                    .col(string("sha256"))
                    .col(json_binary("data"))
                    .col(timestamp_with_time_zone("created_at"))
                    .col(timestamp_with_time_zone("expires_at"))
                    .primary_key(
                        Index::create()
                            .col("format")
                            .col("parser_version")
                            .col("sha256"),
                    )
                    .to_owned(),
            )
            .await
    }
}
