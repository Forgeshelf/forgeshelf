//! Packages built from a recipe by 0.5.1 or earlier carry maintainer
//! scripts that keep their markers where the server's account writes:
//! every recipe gets a new revision, so its packages are built again with
//! the new scripts and clients upgrade to them.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // A removed recipe set again carries on after its last revision
        // and its packages: it needs none.
        manager
            .exec_stmt(
                Query::update()
                    .table("recipes")
                    .value("revision", Expr::col("revision").add(1))
                    .and_where(Expr::col("deleted_at").is_null())
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // A revision is never reused.
        Ok(())
    }
}
