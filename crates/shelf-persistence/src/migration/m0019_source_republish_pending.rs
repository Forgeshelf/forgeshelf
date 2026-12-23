//! A source made private stays listed by the indexes published before:
//! `republish_pending` holds until every public shelf was published again.
//! `republish_generation` grows with each mark, so that a publication
//! clears only the mark it saw.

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
                    .table("sources")
                    .add_column(boolean("republish_pending").default(false))
                    .to_owned(),
            )
            .await?;
        // SQLite alters one column at a time.
        manager
            .alter_table(
                Table::alter()
                    .table("sources")
                    .add_column(big_integer("republish_generation").default(0))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("sources")
                    .drop_column("republish_generation")
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table("sources")
                    .drop_column("republish_pending")
                    .to_owned(),
            )
            .await
    }
}
