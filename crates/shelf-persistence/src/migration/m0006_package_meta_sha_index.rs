//! `package_meta` is looked up by asset SHA-256 alone (every format and
//! parser version at once): its primary key starts with `format`, so that
//! lookup needs its own index.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_index(
                Index::create()
                    .name("ix_package_meta_sha256")
                    .table("package_meta")
                    .col("sha256")
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .name("ix_package_meta_sha256")
                    .table("package_meta")
                    .to_owned(),
            )
            .await
    }
}
