//! Digests read from a release's checksum files are only claimed by its
//! publisher: `assets.sha256_claimed` tells them from the digests a forge
//! computes, and the headers parsed for a claimed digest are kept apart per
//! source (`package_meta.scope`, the source id; empty for a forge's digest).
//!
//! Which stored digests were claimed is unknown but for GitHub (always its
//! own) and built packages (computed here): the others count as claimed
//! until their next synchronization. Parsed headers may already mix
//! sources: they are dropped and parsed again.

use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

fn package_meta(scoped: bool) -> TableCreateStatement {
    let mut table = Table::create();
    table
        .table("package_meta")
        .col(string("format"))
        .col(integer("parser_version"))
        .col(string("sha256"));
    if scoped {
        table.col(string("scope").default(""));
    }
    table
        .col(string("status"))
        .col(string_null("package_name"))
        .col(string_null("package_version"))
        .col(string_null("package_arch"))
        .col(json_binary_null("data"))
        .col(text_null("error"))
        .col(integer("attempts").default(0))
        .col(timestamp_with_time_zone_null("retry_at"))
        .col(timestamp_with_time_zone("updated_at"));
    let mut key = Index::create();
    key.col("format").col("parser_version").col("sha256");
    if scoped {
        key.col("scope");
    }
    table.primary_key(&mut key);
    table.to_owned()
}

async fn recreate_package_meta(manager: &SchemaManager<'_>, scoped: bool) -> Result<(), DbErr> {
    manager
        .drop_table(Table::drop().table("package_meta").to_owned())
        .await?;
    manager.create_table(package_meta(scoped)).await?;
    for (name, column) in [
        ("ix_package_meta_sha256", "sha256"),
        ("ix_package_meta_package_name", "package_name"),
    ] {
        manager
            .create_index(
                Index::create()
                    .name(name)
                    .table("package_meta")
                    .col(column)
                    .to_owned(),
            )
            .await?;
    }
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("assets")
                    .add_column(boolean("sha256_claimed").default(true))
                    .to_owned(),
            )
            .await?;
        let github_releases = Query::select()
            .column(("releases", "id"))
            .from("releases")
            .inner_join(
                "sources",
                Expr::col(("sources", "id")).equals(("releases", "source_id")),
            )
            .inner_join(
                "forges",
                Expr::col(("forges", "id")).equals(("sources", "forge_id")),
            )
            .and_where(Expr::col(("forges", "kind")).eq("github"))
            .to_owned();
        let forge_digests = Query::update()
            .table("assets")
            .value("sha256_claimed", false)
            .cond_where(
                Cond::any()
                    .add(Expr::col("forge_asset_id").like("built:%"))
                    .add(Expr::col("release_id").in_subquery(github_releases)),
            )
            .to_owned();
        let db = manager.get_connection();
        db.execute(&forge_digests).await?;
        recreate_package_meta(manager, true).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        recreate_package_meta(manager, false).await?;
        manager
            .alter_table(
                Table::alter()
                    .table("assets")
                    .drop_column("sha256_claimed")
                    .to_owned(),
            )
            .await
    }
}
