//! Shelves managed for one source (`/gh/{owner}/{repo}/…`): `source_id`
//! names it; null for the shelves administrators manage.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("shelves")
                    .add_column(uuid_null("source_id"))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("shelves")
                    .drop_column("source_id")
                    .to_owned(),
            )
            .await
    }
}
