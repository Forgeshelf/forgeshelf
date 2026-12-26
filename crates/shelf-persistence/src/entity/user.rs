use sea_orm::entity::prelude::*;

/// A user account. `role` is a `Role`.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "users")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    #[sea_orm(unique)]
    pub username: String,
    pub display_name: String,
    pub password_hash: String,
    pub role: String,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
    pub disabled_at: Option<DateTimeUtc>,
    /// Identity provider of an external account; null for local ones.
    pub provider: Option<String>,
    /// The provider's stable subject for the account.
    pub external_id: Option<String>,
    /// A role set by hand, which sign-ins through a provider leave alone.
    pub role_pinned: bool,
    /// Sessions issued under another epoch are void.
    pub session_epoch: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
