use sea_orm::entity::prelude::*;

/// A key signing repository metadata; `shelf_id` null for the instance
/// key. `kind`: `openpgp` (apt, rpm) or `jar` (F-Droid).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "signing_keys")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub shelf_id: Option<Uuid>,
    pub kind: String,
    pub fingerprint: String,
    pub algorithm: String,
    #[sea_orm(column_type = "Text")]
    pub public_key: String,
    #[sea_orm(column_type = "Text")]
    pub secret_key: String,
    pub created_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
