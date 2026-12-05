//! OpenPGP keys signing the repository metadata: the instance key
//! (`shelf_id` null) and, later, optional per-shelf keys.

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
                    .table("signing_keys")
                    .col(pk_uuid("id"))
                    .col(uuid_null("shelf_id"))
                    .col(string("fingerprint"))
                    .col(string("algorithm"))
                    .col(text("public_key"))
                    // ASCII-armored, protected by the configured passphrase
                    // when there is one.
                    .col(text("secret_key"))
                    .col(timestamp_with_time_zone("created_at"))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_signing_keys_shelf")
                            .from("signing_keys", "shelf_id")
                            .to("shelves", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("signing_keys").to_owned())
            .await
    }
}
