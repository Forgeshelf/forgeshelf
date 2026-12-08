//! Rules from a provider's groups to a role or grants, and `users.role_pinned`:
//! a role set by hand that sign-ins leave alone.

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
                    .table("group_rules")
                    .col(pk_uuid("id"))
                    // `oidc`, `github`…
                    .col(string("provider"))
                    // The group as the provider sends it.
                    .col(string("group_name"))
                    // Either `admin` (the role)…
                    .col(string_null("role"))
                    // …or a grant: object kind and id (nil for the instance), level.
                    .col(string_null("object_kind"))
                    .col(uuid_null("object_id"))
                    .col(string_null("level"))
                    .col(timestamp_with_time_zone("created_at"))
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table("users")
                    .add_column(boolean("role_pinned").default(false))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("users")
                    .drop_column("role_pinned")
                    .to_owned(),
            )
            .await?;
        manager
            .drop_table(Table::drop().table("group_rules").to_owned())
            .await
    }
}
