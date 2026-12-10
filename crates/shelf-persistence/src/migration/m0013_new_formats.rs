//! The default shelf of each format added after the first version
//! (Alpine, Arch, AppImage), as the first migration created those of apt, rpm and
//! F-Droid. They start private: on an instance whose shelves serve private
//! sources, a new public shelf would expose their packages to anyone. An admin
//! makes them public.

use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;
use shelf_core::model::{ShelfFormat, Visibility};
use uuid::Uuid;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// Formats whose default shelf this migration creates.
const FORMATS: [ShelfFormat; 3] = [
    ShelfFormat::Alpine,
    ShelfFormat::Arch,
    ShelfFormat::AppImage,
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let now = chrono::Utc::now();
        for format in FORMATS {
            let exists = db
                .query_one(
                    &Query::select()
                        .column("id")
                        .from("shelves")
                        .and_where(Expr::col("format").eq(format.as_str()))
                        .and_where(Expr::col("slug").eq("default"))
                        .to_owned(),
                )
                .await?
                .is_some();
            if exists {
                continue;
            }
            manager
                .exec_stmt(
                    Query::insert()
                        .into_table("shelves")
                        .columns([
                            "id",
                            "format",
                            "slug",
                            "name",
                            "visibility",
                            "auto_include",
                            "created_at",
                            "updated_at",
                        ])
                        .values_panic([
                            Uuid::now_v7().into(),
                            format.as_str().into(),
                            "default".into(),
                            "Default".into(),
                            Visibility::Private.as_str().into(),
                            true.into(),
                            now.into(),
                            now.into(),
                        ])
                        .to_owned(),
                )
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for format in FORMATS {
            manager
                .exec_stmt(
                    Query::delete()
                        .from_table("shelves")
                        .and_where(Expr::col("format").eq(format.as_str()))
                        .and_where(Expr::col("slug").eq("default"))
                        .to_owned(),
                )
                .await?;
        }
        Ok(())
    }
}
