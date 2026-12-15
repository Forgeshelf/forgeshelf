//! `package_meta` is looked up by package name (the recipe warnings about
//! other sources publishing the same name): that lookup needs an index.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_index(
                Index::create()
                    .name("ix_package_meta_package_name")
                    .table("package_meta")
                    .col("package_name")
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .name("ix_package_meta_package_name")
                    .table("package_meta")
                    .to_owned(),
            )
            .await
    }
}
