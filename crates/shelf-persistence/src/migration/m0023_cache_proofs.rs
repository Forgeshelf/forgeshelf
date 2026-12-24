//! `cache_proofs`: the origins that downloaded and verified each cached
//! file, the only ones it is served through. Who downloaded the files
//! cached before is unknown: they are proven by no origin, and downloaded
//! again from each origin on its next request.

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
                    .table("cache_proofs")
                    .if_not_exists()
                    .col(string("sha256"))
                    .col(uuid("forge_id"))
                    .col(string("owner"))
                    .col(string("repo"))
                    .col(timestamp_with_time_zone("created_at"))
                    .primary_key(
                        Index::create()
                            .col("sha256")
                            .col("forge_id")
                            .col("owner")
                            .col("repo"),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_cache_proofs_entry")
                            .from("cache_proofs", "sha256")
                            .to("cache_entries", "sha256")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("ix_cache_proofs_origin")
                    .table("cache_proofs")
                    .col("forge_id")
                    .col("owner")
                    .col("repo")
                    .if_not_exists()
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("cache_proofs").to_owned())
            .await
    }
}
