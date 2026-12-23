//! The first revision of a recipe whose built packages may be published.
//! A recipe stored before a rule it breaks (a name reserved since) may have
//! built packages under that name: once it is replaced, the packages of its
//! revisions are never published again, only those built after.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let mut column = integer("published_from");
        column.default(0);
        manager
            .alter_table(
                Table::alter()
                    .table("recipes")
                    .add_column(column)
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("recipes")
                    .drop_column("published_from")
                    .to_owned(),
            )
            .await
    }
}
