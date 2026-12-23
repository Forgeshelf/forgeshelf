//! `recipes.published_from`: the first revision whose built packages may
//! be published.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // SQLite may run it without a transaction: a second run after a
        // failed one must not add the column twice.
        if !manager.has_column("recipes", "published_from").await? {
            let mut column = integer("published_from");
            column.default(0);
            manager
                .alter_table(
                    Table::alter()
                        .table("recipes")
                        .add_column(column)
                        .to_owned(),
                )
                .await?;
        }
        // Nothing built before is trusted: m0021 builds it all again, and a
        // recipe fixed before the upgrade cannot fall back on what it built
        // while invalid. A removed recipe set again starts above.
        for (deleted, floor) in [
            (false, Expr::col("revision")),
            (true, Expr::col("revision").add(1)),
        ] {
            let deleted_at = Expr::col("deleted_at");
            manager
                .exec_stmt(
                    Query::update()
                        .table("recipes")
                        .value("published_from", floor)
                        .and_where(if deleted {
                            deleted_at.is_not_null()
                        } else {
                            deleted_at.is_null()
                        })
                        .to_owned(),
                )
                .await?;
        }
        Ok(())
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
